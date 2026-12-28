//! 命名管道由当前用户 SID 拥有，受保护 DACL 仅授权该 SID，禁止远程客户端。
use std::{ffi::c_void, io, mem::size_of, os::windows::io::AsRawHandle, ptr::null_mut};
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_PIPE_BUSY, LocalFree},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SDDL_REVISION_1, SE_KERNEL_OBJECT,
        },
        GetTokenInformation, OWNER_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY,
        TOKEN_USER, TokenUser,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

pub type Client = NamedPipeClient;

struct Local(*mut c_void);
impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: 仅封装下列 Win32 API 成功时返回的 LocalAlloc 内存。
        unsafe {
            LocalFree(self.0);
        }
    }
}

fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = null_mut();
    // SAFETY: 调用方保持 SID 所在的 token 缓冲区或安全描述符存活。
    unsafe {
        if sid.is_null() || ConvertSidToStringSidW(sid, &mut text) == 0 {
            return Err(io::Error::last_os_error());
        }
        let _allocation = Local(text.cast());
        let mut len = 0;
        while *text.add(len) != 0 {
            len += 1;
        }
        Ok(String::from_utf16_lossy(std::slice::from_raw_parts(
            text, len,
        )))
    }
}

fn current_sid() -> io::Result<String> {
    let mut token = null_mut();
    let mut bytes = 0;
    // SAFETY: TOKEN_USER 和附带的 SID 共享按指针对齐的缓冲区。句柄只关闭一次。
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        GetTokenInformation(token, TokenUser, null_mut(), 0, &mut bytes);
        let mut data = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            data.as_mut_ptr().cast(),
            bytes,
            &mut bytes,
        );
        let error = io::Error::last_os_error();
        CloseHandle(token);
        if ok == 0 {
            return Err(error);
        }
        sid_text((*data.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

fn path(name: &str, sid: &str) -> String {
    format!(r"\\.\pipe\KeyBridge-{sid}-{name}")
}

pub async fn connect(name: &str) -> io::Result<Client> {
    let sid = current_sid()?;
    let path = path(name, &sid);
    let client = loop {
        match ClientOptions::new().open(&path) {
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            result => break result?,
        }
    };
    let mut owner = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: 管道在查询时仍打开，owner 仅在描述符释放前使用。发送配置前检查服务端所有者。
    unsafe {
        let code = GetSecurityInfo(
            client.as_raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        );
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code as i32));
        }
        let _allocation = Local(descriptor);
        if sid_text(owner)? != sid {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    Ok(client)
}

fn create(path: &str, sid: &str, first: bool) -> io::Result<NamedPipeServer> {
    let sddl: Vec<u16> = format!("O:{sid}D:P(A;;GA;;;{sid})\0")
        .encode_utf16()
        .collect();
    let mut descriptor = null_mut();
    // SAFETY: SDDL 以 NUL 结尾，安全描述符在 CreateNamedPipeW 返回后才释放。
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let _allocation = Local(descriptor);
        let mut attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(path, std::ptr::addr_of_mut!(attrs).cast())
    }
}

pub struct Listener {
    path: String,
    sid: String,
    server: NamedPipeServer,
}

impl Listener {
    pub fn bind(name: &str) -> io::Result<Self> {
        let sid = current_sid()?;
        let path = path(name, &sid);
        let server = create(&path, &sid, true)?;
        Ok(Self { path, sid, server })
    }

    pub async fn accept(&mut self) -> io::Result<NamedPipeServer> {
        self.server.connect().await?;
        let next = create(&self.path, &self.sid, false)?;
        Ok(std::mem::replace(&mut self.server, next))
    }
}
