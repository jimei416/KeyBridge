//! 本机单用户控制协议。独立 I/O 线程仅负责帧读写，所有变更串行交给服务控制线程。
mod protocol;
pub use protocol::*;

#[cfg(unix)]
#[allow(unsafe_code)]
#[path = "unix.rs"]
mod transport;
#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "windows.rs"]
mod transport;

use serde::{Serialize, de::DeserializeOwned};
use std::{
    io,
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    runtime::Builder,
    sync::{Semaphore, broadcast, oneshot},
    time::timeout,
};

const IO_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECTIONS: usize = 16;

fn check_name(name: &str) -> io::Result<()> {
    if name.is_empty()
        || name.len() > 48
        || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(())
}

async fn write_frame(
    stream: &mut (impl AsyncWrite + Unpin),
    value: &impl Serialize,
) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > MAX_FRAME {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    timeout(IO_TIMEOUT, async {
        stream.write_u16(VERSION).await?;
        stream.write_u32(bytes.len() as u32).await?;
        stream.write_all(&bytes).await?;
        stream.flush().await
    })
    .await?
}

async fn read_frame<T: DeserializeOwned>(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<T> {
    if stream.read_u16().await? != VERSION {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let len = stream.read_u32().await? as usize;
    if len > MAX_FRAME {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut bytes = vec![0; len];
    stream.read_exact(&mut bytes).await?;
    serde_json::from_slice(&bytes).map_err(|_| io::ErrorKind::InvalidData.into())
}

async fn exchange(name: &str, request: &Request) -> io::Result<(transport::Client, Reply)> {
    check_name(name)?;
    let mut stream = timeout(IO_TIMEOUT, transport::connect(name)).await??;
    write_frame(&mut stream, request).await?;
    let reply = timeout(REQUEST_TIMEOUT + IO_TIMEOUT, read_frame(&mut stream)).await??;
    Ok((stream, reply))
}

pub async fn call(name: &str, request: &Request) -> io::Result<Reply> {
    Ok(exchange(name, request).await?.1)
}

/// 同步 CLI 客户端。Tauri 异步命令直接使用 call。
pub fn call_blocking(name: &str, request: &Request) -> io::Result<Reply> {
    Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(call(name, request))
}

pub struct Subscription(transport::Client);
impl Subscription {
    pub async fn connect(name: &str) -> io::Result<Self> {
        match exchange(name, &Request::SubscribeEvents).await? {
            (stream, Reply::Subscribed) => Ok(Self(stream)),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }

    pub async fn recv(&mut self) -> io::Result<Event> {
        match read_frame(&mut self.0).await? {
            Reply::Event(event) => Ok(event),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

pub struct Call {
    pub request: Request,
    reply: oneshot::Sender<Reply>,
}
impl Call {
    pub fn respond(self, reply: Reply) {
        let _ = self.reply.send(reply);
    }
}

type Events = broadcast::Sender<Event>;

async fn serve(
    mut stream: impl AsyncRead + AsyncWrite + Unpin,
    queue: mpsc::SyncSender<Call>,
    events: Events,
    notify: Arc<dyn Fn() + Send + Sync>,
) -> io::Result<()> {
    let mut subscription = None;
    let reply = match timeout(IO_TIMEOUT, read_frame::<Request>(&mut stream)).await? {
        Err(err) => Reply::Error(match err.kind() {
            io::ErrorKind::Unsupported => ErrorCode::UnsupportedVersion,
            io::ErrorKind::InvalidInput => ErrorCode::TooLarge,
            _ => ErrorCode::InvalidRequest,
        }),
        Ok(Request::SubscribeEvents) => {
            subscription = Some(events.subscribe());
            Reply::Subscribed
        }
        Ok(request) => {
            let (reply, receiver) = oneshot::channel();
            if queue.try_send(Call { request, reply }).is_err() {
                Reply::Error(ErrorCode::Busy)
            } else {
                notify();
                timeout(REQUEST_TIMEOUT, receiver)
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or(Reply::Error(ErrorCode::Unavailable))
            }
        }
    };
    if let Err(err) = write_frame(&mut stream, &reply).await {
        if err.kind() != io::ErrorKind::InvalidInput {
            return Err(err);
        }
        write_frame(&mut stream, &Reply::Error(ErrorCode::TooLarge)).await?;
    }
    if let Some(mut subscription) = subscription {
        loop {
            let event = tokio::select! {
                _ = stream.read_u8() => break,
                event = subscription.recv() => match event {
                    Ok(event) => event,
                    Err(broadcast::error::RecvError::Lagged(count)) => Event::Dropped { count },
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            };
            write_frame(&mut stream, &Reply::Event(event)).await?;
        }
    } else {
        // Windows 在客户端读完前关闭服务端可能丢弃缓冲区。正常客户端读完即关闭。
        let _ = timeout(IO_TIMEOUT, stream.read_u8()).await;
    }
    Ok(())
}

pub struct Server {
    queue: mpsc::Receiver<Call>,
    events: Events,
    stop: Option<oneshot::Sender<()>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Server {
    pub fn bind(name: &str) -> io::Result<Self> {
        Self::bind_with_notify(name, || {})
    }

    /// 回调仅唤醒控制线程，不能在这里启动后端或等待处理结果。
    pub fn bind_with_notify(
        name: &str,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> io::Result<Self> {
        check_name(name)?;
        let notify = Arc::new(notify);
        let name = name.to_owned();
        let (tx, queue) = mpsc::sync_channel(CONNECTIONS);
        let (events, _) = broadcast::channel(64);
        let publisher = events.clone();
        let (stop, mut shutdown) = oneshot::channel();
        let (ready, startup) = mpsc::sync_channel(1);
        let runtime = Builder::new_current_thread().enable_all().build()?;
        let worker = thread::Builder::new().name("keybridge-ipc".into()).spawn(move || {
            runtime.block_on(async move {
                let mut listener = match transport::Listener::bind(&name) {
                    Ok(listener) => listener,
                    Err(err) => { let _ = ready.send(Err(err)); return; }
                };
                if ready.send(Ok(())).is_err() { return; }
                let permits = Arc::new(Semaphore::new(CONNECTIONS));
                loop {
                    let stream = tokio::select! {
                        _ = &mut shutdown => break,
                        result = listener.accept() => match result {
                            Ok(stream) => stream,
                            Err(_) => { tokio::time::sleep(Duration::from_millis(100)).await; continue; }
                        }
                    };
                    let Ok(permit) = permits.clone().try_acquire_owned() else { continue; };
                    let queue = tx.clone();
                    let events = publisher.clone();
                    let notify = notify.clone();
                    tokio::spawn(async move {
                        let _permit = permit;
                        let _ = serve(stream, queue, events, notify).await;
                    });
                }
            });
        })?;
        startup.recv().map_err(|_| io::ErrorKind::BrokenPipe)??;
        Ok(Self {
            queue,
            events,
            stop: Some(stop),
            worker: Some(worker),
        })
    }

    pub fn try_recv(&self) -> Result<Call, mpsc::TryRecvError> {
        loop {
            let call = self.queue.try_recv()?;
            if !call.reply.is_closed() {
                return Ok(call);
            }
        }
    }

    pub fn publish(&self, event: Event) {
        let _ = self.events.send(event);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(label: &str) -> String {
        format!("test-{label}-{}", std::process::id())
    }

    #[tokio::test]
    async fn requests_subscriptions_and_reconnect_use_real_transport() {
        let name = endpoint("events");
        let server = Server::bind(&name).unwrap();
        assert!(Server::bind(&name).is_err());
        assert!(Server::bind("../bad").is_err());
        let mut events = Subscription::connect(&name).await.unwrap();
        for _ in 0..2 {
            let client = {
                let name = name.clone();
                tokio::spawn(async move { call(&name, &Request::Pause).await.unwrap() })
            };
            let call = timeout(Duration::from_secs(3), async {
                loop {
                    if let Ok(call) = server.try_recv() {
                        break call;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            assert!(matches!(call.request, Request::Pause));
            call.respond(Reply::Error(ErrorCode::Unavailable));
            assert!(matches!(
                client.await.unwrap(),
                Reply::Error(ErrorCode::Unavailable)
            ));
            server.publish(Event::ReloadRejected);
            assert_eq!(
                timeout(IO_TIMEOUT, events.recv()).await.unwrap().unwrap(),
                Event::ReloadRejected
            );
        }
        drop(events);
        drop(server);
        assert!(call(&name, &Request::GetStatus).await.is_err());
        let _next = Server::bind(&name).unwrap();
    }

    #[tokio::test]
    async fn rejects_bad_frames_before_dispatch_and_shuts_down_with_idle_clients() {
        let name = endpoint("frames");
        let server = Server::bind(&name).unwrap();
        let _idle = transport::connect(&name).await.unwrap();
        for (version, len, body, code) in [
            (VERSION + 1, 0, "", ErrorCode::UnsupportedVersion),
            (VERSION, MAX_FRAME + 1, "", ErrorCode::TooLarge),
            (VERSION, 8, "\"inject\"", ErrorCode::InvalidRequest),
        ] {
            let mut stream = transport::connect(&name).await.unwrap();
            let mut frame = version.to_be_bytes().to_vec();
            frame.extend((len as u32).to_be_bytes());
            frame.extend(body.as_bytes());
            stream.write_all(&frame).await.unwrap();
            assert!(
                matches!(timeout(IO_TIMEOUT,read_frame::<Reply>(&mut stream)).await.unwrap().unwrap(),Reply::Error(reason) if reason==code)
            );
        }
        assert!(server.try_recv().is_err());
        drop(server);
    }

    #[test]
    fn allowlist_rejects_extra_fields_and_unsupported_commands() {
        for raw in [
            r#"{"preview_rule":{"key":4,"extra":true}}"#,
            r#"{"execute":{"program":"something"}}"#,
        ] {
            assert!(serde_json::from_str::<Request>(raw).is_err());
        }
    }
}
