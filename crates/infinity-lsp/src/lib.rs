//! Stdio implementation of full-document synchronization and push diagnostics.
use infinity_ast::Diagnostic;
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

const MAX_FRAME: usize = 8 * 1024 * 1024;

fn receive(input: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut length = None;
    for index in 0..16 {
        let mut line = String::new();
        if input.take(1025).read_line(&mut line)? == 0 {
            if index == 0 {
                return Ok(None);
            }
            break;
        }
        if line == "\r\n" || line == "\n" {
            let Some(length) = length.filter(|n| *n <= MAX_FRAME) else {
                break;
            };
            let mut frame = vec![0; length];
            input.read_exact(&mut frame)?;
            return serde_json::from_slice(&frame)
                .map(Some)
                .map_err(io::Error::other);
        }
        if let Some((header, value)) = line.split_once(':') {
            if header.eq_ignore_ascii_case("content-length") && length.is_none() {
                length = value.trim().parse::<usize>().ok();
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid LSP frame",
    ))
}

fn send(output: &mut impl Write, message: Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(&message)?;
    write!(output, "Content-Length: {}\r\n\r\n", bytes.len())?;
    output.write_all(&bytes)?;
    output.flush()
}

fn position(source: &str, offset: usize) -> Value {
    let mut offset = offset.min(source.len());
    while !source.is_char_boundary(offset) {
        offset -= 1;
    }
    let prefix = &source[..offset];
    let row = prefix.bytes().filter(|&b| b == b'\n').count();
    let column = prefix
        .rsplit('\n')
        .next()
        .unwrap_or("")
        .encode_utf16()
        .count();
    json!({ "line": row, "character": column })
}

/// Serve LSP using a compiler callback that returns the first diagnostic.
pub fn serve(
    mut input: impl BufRead,
    mut output: impl Write,
    diagnose: impl Fn(&str) -> Result<(), Diagnostic>,
) -> io::Result<()> {
    let mut initialized = false;
    let mut shutdown = false;
    while let Some(message) = receive(&mut input)? {
        let id = message.get("id").cloned();
        let method = message["method"].as_str().unwrap_or("");
        let params = &message["params"];
        match method {
            "exit" => {
                return if shutdown {
                    Ok(())
                } else {
                    Err(io::Error::other("LSP exited before shutdown"))
                };
            }
            "initialize" if !initialized => {
                if let Some(id) = id {
                    initialized = true;
                    send(
                        &mut output,
                        json!({ "jsonrpc": "2.0", "id": id, "result": {
                            "capabilities": { "positionEncoding": "utf-16", "textDocumentSync": { "openClose": true, "change": 1 } },
                            "serverInfo": { "name": "INFINITY", "version": env!("CARGO_PKG_VERSION") }
                        }}),
                    )?;
                }
            }
            "shutdown" if initialized && !shutdown => {
                if let Some(id) = id {
                    shutdown = true;
                    send(
                        &mut output,
                        json!({ "jsonrpc": "2.0", "id": id, "result": null }),
                    )?;
                }
            }
            "textDocument/didOpen" | "textDocument/didChange" | "textDocument/didClose"
                if initialized && !shutdown && id.is_none() =>
            {
                if let Some(uri) = params["textDocument"]["uri"].as_str() {
                    let source = if method == "textDocument/didChange" {
                        params["contentChanges"]
                            .as_array()
                            .and_then(|changes| changes.last())
                            .and_then(|full| full["text"].as_str())
                    } else {
                        params["textDocument"]["text"].as_str()
                    };
                    let diagnostics = source.and_then(|source| diagnose(source).err().map(|error| json!({
                        "severity": 1, "source": "infinity", "message": error.message,
                        "range": { "start": position(source, error.span.start), "end": position(source, error.span.end) }
                    }))).into_iter().collect::<Vec<_>>();
                    let mut publish = json!({ "uri": uri, "diagnostics": diagnostics });
                    if let Some(version) = params["textDocument"]["version"].as_i64() {
                        publish["version"] = json!(version);
                    }
                    send(
                        &mut output,
                        json!({ "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": publish }),
                    )?;
                }
            }
            _ => {
                if let Some(id) = id {
                    let (code, message) = if shutdown {
                        (-32600, "Server has shut down")
                    } else if !initialized {
                        (-32002, "Server not initialized")
                    } else {
                        (-32601, "Method not found")
                    };
                    send(
                        &mut output,
                        json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
                    )?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utf16_columns_and_framing() {
        assert_eq!(position("🐚x", 4), json!({ "line": 0, "character": 2 }));
        let original = json!({"method":"initialize","id":1});
        let mut framed = vec![];
        send(&mut framed, original.clone()).unwrap();
        assert_eq!(receive(&mut framed.as_slice()).unwrap(), Some(original));
    }
}
