//! Host-controlled model inference. Source programs can supply prompts only.
use std::{
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const LIMIT: usize = 64 * 1024;

/// Model provider with a typed boundary for generated text and failures.
pub trait Provider: Send + Sync {
    fn infer(&self, prompt: &str) -> Result<String, String>;
}

/// Default host, with no configured model.
pub struct Disabled;

impl Provider for Disabled {
    fn infer(&self, _: &str) -> Result<String, String> {
        Err("AI provider is disabled".into())
    }
}

/// Invoke a host-selected executable using UTF-8 prompt on stdin and response on stdout.
pub struct CommandProvider {
    pub executable: PathBuf,
    pub arguments: Vec<String>,
    pub timeout: Duration,
}

impl Provider for CommandProvider {
    fn infer(&self, prompt: &str) -> Result<String, String> {
        if prompt.len() > LIMIT {
            return Err("AI prompt exceeds 64 KiB".into());
        }
        let mut child = Command::new(&self.executable)
            .args(&self.arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot start AI provider: {e}"))?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let prompt = prompt.as_bytes().to_vec();
        let (write_tx, write_rx) = mpsc::channel();
        let (read_tx, read_rx) = mpsc::channel();
        let result = (|| {
            thread::Builder::new()
                .spawn(move || {
                    let sent = stdin.write_all(&prompt);
                    drop(stdin);
                    let _ = write_tx.send(sent);
                })
                .map_err(|e| e.to_string())?;
            thread::Builder::new()
                .spawn(move || {
                    let mut bytes = Vec::new();
                    let result = stdout
                        .take((LIMIT + 1) as u64)
                        .read_to_end(&mut bytes)
                        .map(|_| bytes);
                    let _ = read_tx.send(result);
                })
                .map_err(|e| e.to_string())?;
            let start = Instant::now();
            let status = loop {
                if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                    break status;
                }
                if start.elapsed() >= self.timeout {
                    return Err("AI provider timed out".into());
                }
                thread::sleep(
                    Duration::from_millis(10).min(self.timeout.saturating_sub(start.elapsed())),
                );
            };
            if !status.success() {
                return Err(format!("AI provider failed ({status})"));
            }
            let remaining = || self.timeout.saturating_sub(start.elapsed());
            let bytes = read_rx
                .recv_timeout(remaining())
                .map_err(|_| "AI response pipe timed out")?
                .map_err(|e| e.to_string())?;
            if bytes.len() > LIMIT {
                return Err("AI response exceeds 64 KiB".into());
            }
            write_rx
                .recv_timeout(remaining())
                .map_err(|_| "AI prompt pipe timed out")?
                .map_err(|e| e.to_string())?;
            String::from_utf8(bytes).map_err(|_| "AI provider emitted invalid UTF-8".into())
        })();
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disabled_model_returns_typed_failure() {
        assert!(Disabled.infer("prompt").is_err());
    }
}
