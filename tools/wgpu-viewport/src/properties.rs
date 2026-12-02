use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Sender, channel};

use winit::event_loop::EventLoopProxy;

use crate::UserEvent;

pub struct Request {
    pub generation: u64,
    pub express_id: u32,
    pub global_id: String,
}

pub fn start_query_worker(source: PathBuf, proxy: EventLoopProxy<UserEvent>) -> Sender<Request> {
    let (send, receive) = channel::<Request>();
    std::thread::spawn(move || {
        while let Ok(request) = receive.recv() {
            let request = receive.try_iter().last().unwrap_or(request);
            let result = query(&source, &request);
            if proxy
                .send_event(UserEvent::Properties(request.generation, result))
                .is_err()
            {
                break;
            }
        }
    });
    send
}

fn query(source: &Path, request: &Request) -> Result<String, String> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("ifc-properties-cli.mjs");
    let output = Command::new("node")
        .arg(script)
        .arg(source)
        .arg(request.express_id.to_string())
        .arg(&request.global_id)
        .output()
        .map_err(|error| format!("Could not run the IFC helper: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_string())
    } else {
        Err(String::from_utf8_lossy(&output.stderr)
            .trim_end()
            .to_string())
    }
}
