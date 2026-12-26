//! 每份运行中快照绑定一个输出线程。后台程序的存活时间与配置生命周期无关。
use keybridge_config::{CompiledConfig, OutputAction, Program};
use keybridge_engine::{Engine, QueuedAction};
use std::{
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
};

#[cfg(target_os = "macos")]
use keybridge_macos::post_text;
#[cfg(target_os = "windows")]
use keybridge_windows::post_text;

const QUEUE_CAPACITY: usize = 16;
const MAX_CHILDREN: usize = 8;
static CHILDREN: AtomicUsize = AtomicUsize::new(0);

pub struct Worker(JoinHandle<()>);

impl Worker {
    pub fn start(engine: &mut Engine, config: &CompiledConfig) -> Result<Option<Self>, String> {
        if config.outputs.is_empty() {
            return Ok(None);
        }
        let outputs = config.outputs.clone();
        let dropped = Arc::default();
        let rx = engine.bind_actions(QUEUE_CAPACITY, Arc::clone(&dropped));
        let thread = thread::Builder::new()
            .name("keybridge-actions".into())
            .spawn(move || {
                for request in rx {
                    let number = request.rule_number();
                    let missed = dropped.swap(0, Ordering::Relaxed);
                    if missed != 0 {
                        eprintln!("output queue full, dropped {missed} actions");
                    }
                    if !request.is_current() {
                        continue;
                    }
                    let ok = match outputs.get(&number) {
                        Some(OutputAction::Text(text)) => post_text(text, || request.is_current()),
                        Some(OutputAction::Command(program)) => launch(program.clone(), request),
                        None => false,
                    };
                    if !ok {
                        eprintln!("rule {number}: action unavailable or cancelled");
                    }
                }
            })
            .map_err(|error| format!("cannot start action worker: {error}"))?;
        Ok(Some(Self(thread)))
    }

    pub fn finished(&self) -> bool {
        self.0.is_finished()
    }

    pub fn join(self) -> Result<(), String> {
        self.0
            .join()
            .map_err(|_| "action worker panicked".to_owned())
    }
}

struct ChildSlot;

impl Drop for ChildSlot {
    fn drop(&mut self) {
        CHILDREN.fetch_sub(1, Ordering::AcqRel);
    }
}

fn command(program: &Program) -> Command {
    let mut command = Command::new(&program.program);
    command
        .args(&program.args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn launch(program: Program, request: QueuedAction) -> bool {
    // 先占用有界名额再开线程。创建线程失败时，闭包析构也会归还名额。
    let active = CHILDREN.fetch_add(1, Ordering::AcqRel);
    let slot = ChildSlot;
    if active >= MAX_CHILDREN {
        return false;
    }
    thread::Builder::new()
        .name("keybridge-command".into())
        .spawn(move || {
            let _slot = slot;
            let available = program.available();
            if !request.is_current() {
                return;
            }
            if !available
                || !command(&program)
                    .status()
                    .is_ok_and(|status| status.success())
            {
                eprintln!("rule {}: command failed", request.rule_number());
            }
        })
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use keybridge_config::compile_toml;

    #[test]
    fn worker_created_only_for_actions_and_exits_on_disconnect() {
        let source = "schema_version=1\nprofile='demo'\n";
        let empty = compile_toml(source).unwrap();
        assert!(
            Worker::start(&mut empty.new_engine(), &empty)
                .unwrap()
                .is_none()
        );
        let config = compile_toml(&format!(
            "{source}[[rules]]\nfrom=4\naction={{type='text',text='example'}}"
        ))
        .unwrap();
        let mut engine = config.new_engine();
        let worker = Worker::start(&mut engine, &config).unwrap().unwrap();
        drop(engine);
        worker.join().unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn command_reaches_worker_from_a_completed_chord() {
        use keybridge_model::{DeviceId, InputCode, InputEvent, KeyCode, PressState};
        use std::time::{Duration, Instant};
        let dir = std::env::temp_dir().join(format!("keybridge-action-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let marker = dir.join("argument with spaces");
        let config = compile_toml(&format!(
            r#"
schema_version=1
profile="test"
[commands.marker.macos]
program="/usr/bin/touch"
args=['{}']
[[rules]]
chord=[4,5]
action={{type="command",name="marker"}}
"#,
            marker.display()
        ))
        .unwrap();
        let mut engine = config.new_engine();
        let worker = Worker::start(&mut engine, &config).unwrap().unwrap();
        engine.bind_foreground().unwrap().publish(Some("test"));
        assert!(!marker.exists());
        for key in [4, 5] {
            let result = engine
                .process(InputEvent {
                    device: DeviceId(0),
                    input: InputCode::Key(KeyCode(key)),
                    state: PressState::Down,
                    timestamp_ns: 0,
                })
                .unwrap();
            if let Some(action) = result.action {
                engine.dispatch_action(action);
            }
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while !marker.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        drop(engine);
        worker.join().unwrap();
        let created = marker.is_file();
        if created {
            std::fs::remove_file(marker).unwrap();
        }
        std::fs::remove_dir(dir).unwrap();
        assert!(created);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn external_program_receives_arguments_literally() {
        let program = Program {
            program: "/usr/bin/printf".into(),
            args: vec!["%s|%s".into(), "a b".into(), "$HOME; *".into()],
        };
        let result = command(&program).stdout(Stdio::piped()).output().unwrap();
        assert!(result.status.success());
        assert_eq!(result.stdout, b"a b|$HOME; *");
    }
}
