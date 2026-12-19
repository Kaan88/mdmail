//! The Claude Code stdio MCP bridge. Each RPC uses its own authenticated loopback request.
use super::history::{ToolCall, ToolDef};
use super::tools::{self, Ctx, Outcome};
use super::Cancel;
use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const NAME: &str = "mdmail";
const FRAME_LIMIT: usize = super::sse::MAX_EVENT;
// Keep room for the CLI while stalled handshakes expire. Authenticated calls share this bound.
const MAX_PEERS: usize = 64;
const HANDSHAKE: Duration = Duration::from_millis(200);
const CALL_WAIT: Duration = Duration::from_secs(3600);
const TOKEN_LENGTH: usize = 48;

pub struct Server {
    pub port: u16,
    pub token: String,
    pub busy: Arc<AtomicBool>,
    /// If a tool already ran, a CLI error can never cause an automatic replay.
    pub used_tool: Arc<AtomicBool>,
    cancel: Cancel,
    thread: Option<JoinHandle<()>>,
}

fn valid_token(token: &str) -> bool {
    token.len() == TOKEN_LENGTH && token.bytes().all(|b| b.is_ascii_hexdigit())
}

fn same_token(expected: &str, actual: &str) -> bool {
    expected.len() == actual.len() &&
        expected.bytes().zip(actual.bytes()).fold(0, |x, (a, b)| x | (a ^ b)) == 0
}

impl Server {
    pub fn start(ctx: &Ctx, defs: &[ToolDef], step: mpsc::Sender<(ToolCall, Outcome)>) -> io::Result<Self> {
        let mut random = [0u8; TOKEN_LENGTH / 2];
        getrandom::fill(&mut random).map_err(|_| io::Error::other("Could not create an MCP token."))?;
        let token: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let expected = token.clone();
        let tools = defs.to_vec();
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let cancel = ctx.signal.child();
        let mut ctx = ctx.clone();
        ctx.signal = cancel.clone();
        let busy = Arc::new(AtomicBool::new(false));
        let used_tool = Arc::new(AtomicBool::new(false));
        let handling = busy.clone();
        let used = used_tool.clone();
        let thread = std::thread::Builder::new().name("assistant-mcp".into()).spawn(move || {
            let serial = Arc::new(Mutex::new(()));
            let mut workers = Vec::<JoinHandle<()>>::new();
            while !ctx.signal.is_cancelled() && ctx.is_valid() {
                match listener.accept() {
                    Ok((socket, _)) => {
                        workers.retain(|worker| !worker.is_finished());
                        if workers.len() >= MAX_PEERS { continue; }
                        let (expected, tools, ctx, step) = (expected.clone(), tools.clone(), ctx.clone(), step.clone());
                        let (used, handling, serial) = (used.clone(), handling.clone(), serial.clone());
                        if let Ok(worker) = std::thread::Builder::new().name("assistant-mcp-peer".into()).spawn(move || {
                            let redactor = ctx.settings.provider_redactor();
                            let _ = connection(socket, &expected, &redactor, |rpc| {
                                // A rewritten RPC identifier cannot be correlated by the client.
                                if redactor.contains_in_json(&rpc["id"]) {
                                    return error(&Value::Null, -32600, "The RPC identifier contains a configured key.");
                                }
                                dispatch(rpc, &tools, |call| {
                                    let _serial = serial.lock().unwrap_or_else(|e| e.into_inner());
                                    used.store(true, Ordering::Release);
                                    handling.store(true, Ordering::Release);
                                    let result = tools::run_tool(&call, &ctx).unwrap_or_else(|message| {
                                        Outcome::error(tools::cap_publication(&format!("Failed: {message}"), tools::MAX_RESULT, &redactor))
                                    });
                                    let _ = step.send((call, result.clone()));
                                    handling.store(false, Ordering::Release);
                                    result
                                })
                            });
                        }) { workers.push(worker); }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(20)),
                    Err(_) => break,
                }
            }
            for worker in workers { let _ = worker.join(); }
        })?;
        Ok(Self { port, token, busy, used_tool, cancel, thread: Some(thread) })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(thread) = self.thread.take() { let _ = thread.join(); }
    }
}

/// Accept exactly one bounded request on a connection, even after the token has matched.
fn connection(mut socket: TcpStream, token: &str, redactor: &super::redact::Redactor,
    dispatch: impl FnOnce(&Value) -> Value) -> io::Result<()> {
    socket.set_nonblocking(false)?;
    socket.set_write_timeout(Some(HANDSHAKE))?;
    let wire = request_frame(&socket)?.and_then(|frame| serde_json::from_slice::<Value>(&frame).ok());
    let response = match wire {
        Some(req) if req["token"].as_str().is_some_and(|t| same_token(token, t)) => dispatch(&req["rpc"]),
        _ => json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32603, "message": "The MCP bridge token was refused."}}),
    };
    let response = redactor.publish(response).map_err(|_| io::Error::other("The provider protocol could not be sent safely."))?;
    socket.write_all(response.as_bytes())?;
    socket.write_all(b"\n")?;
    socket.flush()
}

fn request_frame(mut socket: &TcpStream) -> io::Result<Option<Vec<u8>>> {
    let deadline = Instant::now() + HANDSHAKE;
    let mut buf = [0; 8192];
    let mut frame = Vec::new();
    loop {
        let Some(left) = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) else { return Ok(None); };
        socket.set_read_timeout(Some(left))?;
        let n = socket.read(&mut buf)?;
        if n == 0 { return Ok(None); }
        let line = buf[..n].iter().position(|&b| b == b'\n');
        let count = line.unwrap_or(n);
        if frame.len() + count > FRAME_LIMIT { return Ok(None); }
        frame.extend_from_slice(&buf[..count]);
        if line.is_some() { return Ok(Some(frame)); }
    }
}

fn dispatch(rpc: &Value, offered: &[ToolDef], call: impl FnOnce(ToolCall) -> Outcome) -> Value {
    let id = &rpc["id"];
    let method = rpc["method"].as_str().unwrap_or_default();
    let result = match method {
        "initialize" => json!({
            "protocolVersion": rpc["params"]["protocolVersion"].as_str().unwrap_or("2024-11-05"),
            "capabilities": {"tools": {}}, "serverInfo": {"name": NAME, "version": "1.0.0"}
        }),
        "ping" => json!({}),
        "tools/list" => json!({"tools": offered.iter().map(|d| json!({
            "name": d.name, "description": d.description, "inputSchema": d.parameters
        })).collect::<Vec<_>>()}),
        "tools/call" => {
            let params = &rpc["params"];
            let Some(name) = params["name"].as_str() else { return error(id, -32602, "Tool name is required."); };
            let args = match params.get("arguments") {
                None => json!({}),
                Some(a) if a.is_object() => a.clone(),
                _ => return error(id, -32602, "Tool arguments must be an object."),
            };
            let outcome = if offered.iter().any(|d| d.name == name) {
                call(ToolCall { id: super::new_id(), name: name.into(), args, invalid: false })
            } else {
                Outcome::error(format!("Unknown tool {name}."))
            };
            json!({"content": [{"type": "text", "text": outcome.content}], "isError": outcome.is_error})
        }
        _ => return error(id, -32601, &format!("Method not found: {method}")),
    };
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

pub(crate) fn read_line<R: BufRead>(reader: &mut R, out: &mut String) -> io::Result<bool> {
    out.clear();
    let len = reader.take((FRAME_LIMIT + 1) as u64).read_line(out)?;
    if len > FRAME_LIMIT { return Err(io::Error::new(io::ErrorKind::InvalidData, "MCP or CLI input line is too large.")); }
    Ok(len > 0)
}

fn write_line(out: &mut impl Write, json: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *out, json)?;
    out.write_all(b"\n")?;
    out.flush()
}

fn exchange(port: u16, wire: &Value) -> io::Result<Value> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut socket = TcpStream::connect_timeout(&address, HANDSHAKE)?;
    socket.set_write_timeout(Some(HANDSHAKE))?;
    socket.set_read_timeout(Some(CALL_WAIT))?;
    write_line(&mut socket, wire)?;
    let mut frame = String::new();
    if !read_line(&mut BufReader::new(socket), &mut frame)? {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "Host connection closed"));
    }
    Ok(serde_json::from_str(&frame)?)
}

fn serve(mut input: impl BufRead, mut output: impl Write, port: u16, token: &str) -> io::Result<()> {
    let mut line = String::new();
    while read_line(&mut input, &mut line)? {
        let response = match serde_json::from_str::<Value>(&line) {
            Err(_) => error(&Value::Null, -32700, "Parse error"),
            Ok(rpc) => {
                if rpc["jsonrpc"] != "2.0" || !rpc["method"].is_string() {
                    error(&Value::Null, -32600, "Invalid Request")
                } else if rpc.get("id").is_none() {
                    continue; // MCP notifications have no response or side effects.
                } else {
                    match exchange(port, &json!({"token": token, "rpc": rpc})) {
                        Ok(reply) => reply,
                        Err(_) => error(&Value::Null, -32603, "Host connection closed"),
                    }
                }
            }
        };
        write_line(&mut output, &response)?;
    }
    Ok(())
}

/// Takes the already-recognized CLI arguments. Invalid input never falls through to the GUI.
pub fn stdio(args: &[std::ffi::OsString]) -> io::Result<()> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "The MCP bridge needs a port and a valid MDMAIL_MCP_TOKEN.");
    let [port] = args else { return Err(invalid()); };
    let port = port.to_str().and_then(|p| p.parse::<u16>().ok()).filter(|p| *p != 0).ok_or_else(invalid)?;
    let token = std::env::var("MDMAIL_MCP_TOKEN").ok().filter(|t| valid_token(t)).ok_or_else(invalid)?;
    serve(io::stdin().lock(), io::stdout().lock(), port, &token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::tools::fake;
    use crate::assistant::config::{Actions, Settings};

    #[test]
    fn stdio_rpc_requires_the_token_on_each_request() {
        let store = fake::store();
        let host = Arc::new(fake::TestHost::new(false));
        let mut settings = Settings::default();
        settings.actions = Actions::Ask;
        let ctx = Ctx::new(&settings, host.clone(), Arc::new(fake::mail(&store, vec![])), Cancel::new());
        let (tx, steps) = mpsc::channel();
        let server = Server::start(&ctx, &tools::tools_for(&settings), tx).unwrap();
        let rpc = |id, method, params| json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let destroy = rpc(2, "tools/call", json!({"name": "delete_folder", "arguments": {"folder": "Clients"}}));
        for token in [Value::Null, json!(""), json!("ab".repeat(24))] {
            let r = exchange(server.port, &json!({"token": token, "rpc": destroy})).unwrap();
            assert!(r["error"]["message"].as_str().unwrap().contains("refused"));
        }
        assert!(host.asked().is_empty() && store.requests().is_empty());

        // A batch of partial handshakes leaves room for a complete, authenticated RPC.
        let address = SocketAddr::from(([127, 0, 0, 1], server.port));
        let stalled: Vec<_> = (0..32).map(|_| {
            let mut socket = TcpStream::connect_timeout(&address, HANDSHAKE).unwrap();
            socket.write_all(b"{").unwrap();
            socket
        }).collect();
        let ping_start = Instant::now();
        let reply = exchange(server.port, &json!({"token": server.token, "rpc": rpc(9, "ping", json!({}))})).unwrap();
        assert_eq!(reply["id"], 9);
        assert!(ping_start.elapsed() < HANDSHAKE * 3);
        drop(stalled);
        let init = rpc(1, "initialize", json!({"protocolVersion": "2025-03-26"}));
        let list = rpc(3, "tools/list", json!({}));
        let unknown = rpc(5, "bogus", json!({}));
        let missing_tool = rpc(6, "tools/call", json!({"name": "disabled_tool"}));
        let ping = rpc(7, "ping", json!({}));
        let malformed = rpc(8, "tools/call", json!({"name": "jmap_request", "arguments": "not an object"}));
        let input = format!("{init}\n{list}\n{destroy}\n{unknown}\n{missing_tool}\n{ping}\n{malformed}\nnot-json\n");
        let denied = exchange(server.port, &json!({"rpc": destroy})).unwrap();
        assert_eq!(denied["error"]["code"], -32603);
        let mut out = vec![];
        serve(input.as_bytes(), &mut out, server.port, &server.token).unwrap();
        let lines: Vec<Value> = String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines[0]["result"]["serverInfo"]["name"], "mdmail");
        assert_eq!(lines[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(lines[1]["result"]["tools"].as_array().unwrap().len(), tools::tools_for(&settings).len());
        assert_eq!(lines[2]["id"], 2);
        assert!(lines[2]["result"]["content"][0]["text"].as_str().unwrap().contains("skipped"));
        assert_eq!(lines[3]["error"]["code"], -32601);
        assert_eq!(lines[4]["result"]["isError"], true);
        assert_eq!(lines[5]["result"], json!({}));
        assert_eq!(lines[6]["error"]["code"], -32602);
        assert_eq!(lines[7]["error"]["code"], -32700);
        assert_eq!(steps.try_recv().unwrap().0.name, "delete_folder");
        assert_eq!(host.asked().len(), 1);
        assert!(store.calls("Mailbox/set").is_empty());
    }
}
