#![cfg(windows)]
#![allow(unsafe_code)]

use std::{
    env, fs,
    os::windows::process::CommandExt,
    process::{self, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::{
    Console::{
        CTRL_C_EVENT, GenerateConsoleCtrlEvent, GetConsoleProcessList, SetConsoleCtrlHandler,
    },
    Threading::CREATE_NO_WINDOW,
};

#[test]
fn inherited_ctrl_c_ignore_still_allows_clean_shutdown() {
    const HELPER: &str = "KEYBRIDGE_TEST_PRIVATE_CONSOLE";
    if env::var_os(HELPER).is_none() {
        // 用独立隐藏控制台运行本测试，避免向 cargo 所在的终端广播 Ctrl+C。
        let helper = Command::new(env::current_exe().unwrap())
            .env(HELPER, "1")
            .creation_flags(CREATE_NO_WINDOW)
            .args([
                "--exact",
                "inherited_ctrl_c_ignore_still_allows_clean_shutdown",
            ])
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&helper.stdout);
        assert!(
            helper.status.success() && stdout.contains("1 passed"),
            "{stdout}{}",
            String::from_utf8_lossy(&helper.stderr)
        );
        return;
    }

    let mut ids = [0; 2];
    assert_eq!(unsafe { GetConsoleProcessList(ids.as_mut_ptr(), 2) }, 1);
    assert_eq!(ids[0], process::id());
    assert_ne!(unsafe { SetConsoleCtrlHandler(None, 1) }, 0);
    let dir = env::temp_dir().join(format!("keybridge-ctrl-c-{}", process::id()));
    fs::create_dir(&dir).unwrap();
    let config = dir.join("config.toml");
    let log = dir.join("stdout.log");
    fs::write(&config, "schema_version=1\nprofile='shutdown'\nrules=[]\n").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_keybridge-daemon"))
        .arg("--config")
        .arg(&config)
        .stdout(Stdio::from(fs::File::create(&log).unwrap()))
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut sent = false;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            break child.wait().unwrap();
        }
        if !sent && fs::read_to_string(&log).is_ok_and(|s| s.contains("capture=NotRequested")) {
            // 仅当控制台中只有启动器和目标服务时才允许广播。
            if unsafe { GetConsoleProcessList(ids.as_mut_ptr(), 2) } == 2
                && ids.contains(&process::id())
                && ids.contains(&child.id())
            {
                sent = unsafe { GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0) } != 0;
            }
        }
        thread::sleep(Duration::from_millis(25));
    };
    let output = fs::read_to_string(&log).unwrap();
    fs::remove_file(config).unwrap();
    fs::remove_file(log).unwrap();
    fs::remove_dir(dir).unwrap();
    assert!(sent, "未能向独立控制台发送 Ctrl+C：{output}");
    assert!(
        status.success() && output.contains("KeyBridge stopped"),
        "{status}: {output}"
    );
}
