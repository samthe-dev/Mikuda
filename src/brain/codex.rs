//! Codex: the installed program, on the user's own ChatGPT plan, open
//! between messages through `codex app-server`.
//!
//! It runs with a home of its own in Mikuda's folder, not the user's
//! `~/.codex`: there it has only Mikuda's tools, no shell, no web search,
//! no plugins and no saved history. The user signs in to that home once.
//! If it still starts anything but Mikuda's tools, the work stops.

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use super::{Ending, ForRequest, Past, Watch, claude_code, on_path, work::TURN};
use crate::{
    door::{self, Service, Visit},
    guard::{Guard, Ticket},
    hands::Hands,
    system::System,
};

/// Silence longer than this, while no action runs, is an error.
const SILENCE: Duration = Duration::from_secs(60);
/// How long starting may take.
const START: Duration = Duration::from_secs(20);
/// After this long without a message, the old screens are of no use.
const AWAY: Duration = Duration::from_secs(30 * 60);
/// A thread with more turns than this starts fresh, to stay fast.
const TURNS_AT_MOST: u32 = 25;
/// How many of the last requests a fresh thread is told about.
const CARRY: usize = 3;
/// The only server whose tools it may use.
const OURS: &str = "mikuda";

/// Its settings: nothing of its own, nothing kept.
const SETTINGS: &str = r#"# Written by Mikuda. Codex here has only Mikuda's tools.
cli_auth_credentials_store = "file"
sandbox_mode = "read-only"
approval_policy = "on-request"
web_search = "disabled"
model_reasoning_effort = "low"

[features]
shell_tool = false

[history]
persistence = "none"
"#;

pub fn find() -> Option<PathBuf> {
    on_path("codex")
}

/// Codex's own home inside Mikuda's folder, with its settings written.
pub fn home(system: &dyn System) -> Result<PathBuf, String> {
    const NO_FOLDER: &str = "I could not write in my own folder.";
    let home = system
        .data_folder()
        .ok_or(NO_FOLDER)?
        .join("codex")
        .join("home");
    fs::create_dir_all(&home).map_err(|_| NO_FOLDER)?;
    fs::write(home.join("config.toml"), SETTINGS).map_err(|_| NO_FOLDER)?;
    Ok(home)
}

/// Whether the user has signed in to Codex for Mikuda.
pub fn signed_in(home: &Path) -> bool {
    home.join("auth.json").is_file()
}

/// What the user types once, in their own shell, to sign in.
pub fn sign_in_words(system: &dyn System, home: &Path) -> String {
    format!(
        "Codex needs its own sign-in for Mikuda, so it sees only Mikuda's tools. Run \
         once:\n    {}\n    codex login",
        system.set_variable("CODEX_HOME", &home.display().to_string())
    )
}

/// A value for `-c`: TOML, which reads JSON strings and lists as they are.
fn toml(value: &Value) -> String {
    value.to_string()
}

fn command(
    file: &Path,
    home: &Path,
    about: &str,
    tools: Option<(&Path, &str)>,
    names: &[&str],
) -> Command {
    let mut command = Command::new(file);
    command.args([
        "-c".into(),
        format!("developer_instructions={}", toml(&json!(about))),
    ]);
    if let Some((us, address)) = tools {
        let set = |command: &mut Command, key: &str, value: String| {
            command.args(["-c".into(), format!("mcp_servers.{OURS}.{key}={value}")]);
        };
        set(&mut command, "command", toml(&json!(us)));
        set(&mut command, "args", toml(&json!(["mcp"])));
        set(
            &mut command,
            "env",
            format!("{{{}={}}}", door::ADDRESS, toml(&json!(address))),
        );
        set(&mut command, "required", "true".into());
        set(&mut command, "enabled_tools", toml(&json!(names)));
        // A Confirm may wait for the user.
        set(&mut command, "tool_timeout_sec", "600".into());
    }
    command
        .arg("app-server")
        .env("CODEX_HOME", home)
        // It must use the user's plan, not bill a key.
        .env_remove("OPENAI_API_KEY")
        .env_remove("CODEX_API_KEY");
    command
}

/// What a line from the program means.
#[derive(Debug, PartialEq)]
enum Line {
    /// The answer to one of our requests.
    Answer {
        id: u64,
        result: Result<Value, String>,
    },
    /// It asks us something and waits.
    Asks {
        id: Value,
        method: String,
        params: Value,
    },
    /// It tells us something.
    Tells {
        method: String,
        params: Value,
    },
    Other,
}

fn read(line: &str) -> Line {
    let Ok(line) = serde_json::from_str::<Value>(line) else {
        return Line::Other;
    };
    let method = line["method"].as_str().map(String::from);
    match (method, line.get("id")) {
        (Some(method), Some(id)) => Line::Asks {
            id: id.clone(),
            method,
            params: line["params"].clone(),
        },
        (Some(method), None) => Line::Tells {
            method,
            params: line["params"].clone(),
        },
        (None, Some(id)) => Line::Answer {
            id: id.as_u64().unwrap_or(u64::MAX),
            result: match line.get("error") {
                Some(error) => Err(error["message"].as_str().unwrap_or_default().into()),
                None => Ok(line["result"].clone()),
            },
        },
        (None, None) => Line::Other,
    }
}

/// Its error in our own plain words.
fn in_words(error: &str) -> String {
    let lower = error.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    if has(&[
        "login",
        "logged in",
        "auth",
        "401",
        "unauthorized",
        "sign in",
    ]) {
        "Codex is not signed in for Mikuda. Choose it again with \"mikuda brain codex\" to see how."
    } else if has(&["limit", "quota", "429"]) {
        "The limit of your Codex plan is reached. Try again later."
    } else if has(&["connection", "network", "internet", "dns", "timed out"]) {
        "Codex cannot reach the internet."
    } else {
        "Codex had an error."
    }
    .into()
}

/// Whether an item is something it may do. Only words, thinking, plans and
/// Mikuda's own tools.
fn allowed(item: &Value) -> bool {
    match item["type"].as_str().unwrap_or_default() {
        "userMessage" | "agentMessage" | "reasoning" | "plan" | "contextCompaction" => true,
        "mcpToolCall" => item["server"] == OURS,
        _ => false,
    }
}

/// What we answer when it asks. Nothing of its own is ever allowed; Mikuda's
/// own tools need no yes here, as the guard asks the user where needed.
fn answer(method: &str, params: &Value) -> Result<Value, String> {
    match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            Ok(json!({"decision": "decline"}))
        }
        "mcpServer/elicitation/request" if params["serverName"] == OURS => {
            Ok(json!({"action": "accept", "content": {}}))
        }
        "mcpServer/elicitation/request" => Ok(json!({"action": "decline"})),
        _ => Err("Mikuda does not allow that.".into()),
    }
}

/// The running program. Dropping it ends it.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// One conversation with it, over its input and its lines.
struct Link {
    input: Box<dyn Write + Send>,
    lines: Receiver<Line>,
    next_id: u64,
}

impl Link {
    fn send(&mut self, message: &Value) -> Result<(), String> {
        writeln!(self.input, "{message}")
            .and_then(|()| self.input.flush())
            .map_err(|_| "Codex ended before it had answered.".to_string())
    }

    /// Ask, and wait for the answer. Whatever it asks meanwhile is answered.
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"method": method, "id": id, "params": params}))?;
        let until = Instant::now() + START;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(Line::Answer { id: got, result }) if got == id => {
                    return result.map_err(|why| in_words(&why));
                }
                Ok(Line::Asks { id, method, params }) => self.reply(id, &method, &params)?,
                Ok(_) => {}
                Err(_) => return Err("Codex did not start.".into()),
            }
        }
    }

    fn reply(&mut self, id: Value, method: &str, params: &Value) -> Result<(), String> {
        let message = match answer(method, params) {
            Ok(result) => json!({"id": id, "result": result}),
            Err(why) => json!({"id": id, "error": {"code": -32601, "message": why}}),
        };
        self.send(&message)
    }

    /// Start: say hello, then open a thread. Gives the thread's id.
    fn begin(&mut self, folder: &Path) -> Result<String, String> {
        self.call(
            "initialize",
            json!({"clientInfo": {
                "name": "mikuda",
                "title": "Mikuda",
                "version": env!("CARGO_PKG_VERSION"),
            }}),
        )?;
        self.send(&json!({"method": "initialized", "params": {}}))?;
        let started = self.call(
            "thread/start",
            json!({
                "cwd": folder,
                "approvalPolicy": "on-request",
                "sandbox": "read-only",
            }),
        )?;
        started["thread"]["id"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| "Codex did not start.".into())
    }
}

/// Codex, open between messages.
struct Warm {
    _running: Option<Running>,
    link: Link,
    thread: String,
    /// What it was started with. Anything else needs a new start.
    about: String,
    acts: bool,
    turns: u32,
    _inside: Option<Visit>,
}

pub struct Codex {
    system: Arc<dyn System>,
    service: Arc<Service>,
    warm: Option<Warm>,
    /// When the last message was sent.
    last: Option<Duration>,
}

impl Codex {
    pub fn new(system: Arc<dyn System>, service: Arc<Service>) -> Self {
        Self {
            system,
            service,
            warm: None,
            last: None,
        }
    }

    /// Start it now if it is not open, so the next message need not wait.
    pub fn warm_up(&mut self, about: &str, acts: bool) -> Result<(), String> {
        if let Some(warm) = &self.warm
            && warm.about == about
            && warm.acts == acts
            && warm.turns < TURNS_AT_MOST
        {
            return Ok(());
        }
        self.warm = None;
        let home = home(&*self.system)?;
        if !signed_in(&home) {
            return Err(sign_in_words(&*self.system, &home));
        }
        let folder = home.parent().map(Path::to_path_buf).unwrap_or(home.clone());
        let mut inside = None;
        let mut tools = None;
        if acts {
            let visit = self.service.seat()?;
            let us = std::env::current_exe().map_err(|_| "I could not find myself.")?;
            tools = Some((us, visit.address.clone()));
            inside = Some(visit);
        }
        let file = find().ok_or("Codex is not installed.")?;
        let tools = tools
            .as_ref()
            .map(|(us, address)| (us.as_path(), address.as_str()));
        let mut running = command(&file, &home, about, tools, &claude_code::TOOLS)
            // Away from any project.
            .current_dir(&folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map(Running)
            .map_err(|_| "Codex could not be started.")?;
        self.system.keep_with_us(&running.0);
        let input: ChildStdin = running
            .0
            .stdin
            .take()
            .ok_or("Codex could not be started.")?;
        let output = running.0.stdout.take().ok_or("Codex said nothing.")?;
        let (give, lines) = channel();
        thread::spawn(move || pass_on(output, &give));
        let mut link = Link {
            input: Box::new(input),
            lines,
            next_id: 0,
        };
        let thread = link.begin(&folder)?;
        self.warm = Some(Warm {
            _running: Some(running),
            link,
            thread,
            about: about.into(),
            acts,
            turns: 0,
            _inside: inside,
        });
        Ok(())
    }

    pub fn run(
        &mut self,
        guard: &Guard,
        ticket: Ticket,
        hands: Option<Arc<Hands>>,
        about: &str,
        request: &str,
        past: &[Past],
    ) -> Ending {
        let mut ending = Ending::default();
        let now = self.system.now();
        let away = self.last.map(|last| now.saturating_sub(last));
        self.last = Some(now);
        let old = self
            .warm
            .as_ref()
            .is_some_and(|warm| warm.turns >= TURNS_AT_MOST);
        if old || away.is_some_and(|away| away > AWAY) {
            self.warm = None;
        }
        // A fresh thread is told the little that matters.
        let mut request = request.to_string();
        if self.warm.is_none()
            && let Some(earlier) = carried(past)
        {
            request = format!("{earlier}\n\n{request}");
        }
        if let Err(why) = self.warm_up(about, hands.is_some()) {
            guard.give_up(ticket, &why);
            return ending;
        }
        if let Some(hands) = &hands {
            request += &hands.surroundings();
        }
        if let Some(hands) = &hands {
            self.service.sit(ticket, hands.clone());
        }
        let result = match self.warm.as_mut() {
            Some(warm) => turn(
                &ForRequest {
                    service: &self.service,
                    guard,
                    ticket,
                },
                warm,
                &request,
                &mut ending,
            ),
            None => Err("Codex could not be started.".into()),
        };
        self.service.stand();
        // Stopped, taken over or broken: end it at once, so it does nothing
        // more. The next message starts it again.
        if result.is_err() || !ending.finished {
            self.warm = None;
        }
        if let Err(why) = result {
            guard.give_up(ticket, &why);
        }
        ending
    }
}

/// One request: a turn, read until it is over.
fn turn(
    watch: &dyn Watch,
    warm: &mut Warm,
    request: &str,
    ending: &mut Ending,
) -> Result<(), String> {
    warm.turns += 1;
    let started = warm.link.call(
        "turn/start",
        json!({
            "threadId": warm.thread,
            "input": [{"type": "text", "text": request}],
            "effort": "low",
        }),
    )?;
    let turn_id = started["turn"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    ending.replies = 1;
    let mut said = String::new();
    let mut last_words = String::new();
    let mut silent = Duration::ZERO;
    loop {
        // Stopped or taken over: leaving here ends the program.
        if watch.over() {
            return Ok(());
        }
        let start = Instant::now();
        let line = warm.link.lines.recv_timeout(TURN);
        silent = if line.is_ok() || watch.busy() {
            Duration::ZERO
        } else {
            silent + start.elapsed()
        };
        match line {
            Ok(Line::Asks { id, method, params }) => warm.link.reply(id, &method, &params)?,
            Ok(Line::Tells { method, params }) => match method.as_str() {
                "item/started" | "item/completed" if !allowed(&params["item"]) => {
                    // Never its own tools: stop the turn before it goes on.
                    let _ = warm.link.send(&json!({
                        "method": "turn/interrupt",
                        "id": u64::MAX,
                        "params": {"threadId": warm.thread, "turnId": turn_id},
                    }));
                    return Err(
                        "Codex tried to use a tool of its own, so I stopped it. Only Mikuda's \
                         tools are allowed."
                            .into(),
                    );
                }
                "item/started" if params["item"]["type"] == "mcpToolCall" => {
                    ending.replies += 1;
                    if !said.trim().is_empty() {
                        last_words = said.trim().into();
                    }
                    said.clear();
                }
                "item/agentMessage/delta" => {
                    said += params["delta"].as_str().unwrap_or_default();
                    watch.say(said.trim());
                }
                "item/completed" if params["item"]["type"] == "agentMessage" => {
                    let text = params["item"]["text"].as_str().unwrap_or_default().trim();
                    if !text.is_empty() {
                        last_words = text.into();
                    }
                }
                "turn/completed" => {
                    let turn = &params["turn"];
                    return match turn["status"].as_str().unwrap_or_default() {
                        "completed" => {
                            if !said.trim().is_empty() && last_words.is_empty() {
                                last_words = said.trim().into();
                            }
                            ending.answer = last_words;
                            ending.finished = true;
                            Ok(())
                        }
                        "interrupted" => Ok(()),
                        _ => Err(in_words(
                            turn["error"]["message"].as_str().unwrap_or_default(),
                        )),
                    };
                }
                "error" if params["willRetry"] == true => {
                    watch.note("Codex had trouble. Trying again.");
                }
                "error" => {
                    return Err(in_words(
                        params["error"]["message"].as_str().unwrap_or_default(),
                    ));
                }
                _ => {}
            },
            Ok(_) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err("Codex ended before it had answered.".into());
            }
            Err(RecvTimeoutError::Timeout) if silent < SILENCE => {}
            Err(RecvTimeoutError::Timeout) => {
                return Err("Codex took too long to answer.".into());
            }
        }
    }
}

/// A job: its own Codex, with only the job's file tools, until the turn is
/// over or the job is. Nothing is kept between jobs.
pub fn job(
    system: &dyn System,
    about: &str,
    request: &str,
    address: &str,
    watch: &dyn Watch,
) -> Result<String, String> {
    let home = home(system)?;
    if !signed_in(&home) {
        return Err(sign_in_words(system, &home));
    }
    let folder = home.parent().map(Path::to_path_buf).unwrap_or(home.clone());
    let us = std::env::current_exe().map_err(|_| "I could not find myself.")?;
    let file = find().ok_or("Codex is not installed.")?;
    let mut running = command(
        &file,
        &home,
        about,
        Some((&us, address)),
        &crate::job::tools::TOOLS,
    )
    // Away from any project, and from the job's folder too: it reaches the
    // files only through Mikuda.
    .current_dir(&folder)
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .spawn()
    .map(Running)
    .map_err(|_| "Codex could not be started.")?;
    system.keep_with_us(&running.0);
    let input: ChildStdin = running
        .0
        .stdin
        .take()
        .ok_or("Codex could not be started.")?;
    let output = running.0.stdout.take().ok_or("Codex said nothing.")?;
    let (give, lines) = channel();
    thread::spawn(move || pass_on(output, &give));
    let mut link = Link {
        input: Box::new(input),
        lines,
        next_id: 0,
    };
    let thread = link.begin(&folder)?;
    let mut warm = Warm {
        _running: Some(running),
        link,
        thread,
        about: about.into(),
        acts: true,
        turns: 0,
        _inside: None,
    };
    let mut ending = Ending::default();
    turn(watch, &mut warm, request, &mut ending)?;
    Ok(ending.answer)
}

/// The last requests and answers, as plain words, for a fresh thread.
fn carried(past: &[Past]) -> Option<String> {
    let last = &past[past.len().saturating_sub(CARRY)..];
    if last.is_empty() {
        return None;
    }
    let short = |text: &str| -> String { text.chars().take(500).collect() };
    let mut text = String::from(
        "A fresh session was started to stay fast. Earlier, the person asked and you answered:",
    );
    for one in last {
        text += &format!(
            "\n- Asked: {}\n  Answered: {}",
            Value::from(short(&one.request)),
            Value::from(short(&one.answer))
        );
    }
    Some(text)
}

fn pass_on(output: impl Read, give: &Sender<Line>) {
    for line in BufReader::new(output).lines() {
        let Ok(line) = line else { return };
        if give.send(read(&line)).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::pretend::{self, Pretend, Screen};

    #[test]
    fn it_gets_only_our_tools_its_own_home_and_no_key() {
        let command = command(
            Path::new("codex"),
            Path::new("C:\\Mikuda\\codex\\home"),
            "You are \"Mikuda\".",
            Some((Path::new("C:\\Mikuda\\mikuda.exe"), "123 secret")),
            &claude_code::TOOLS,
        );
        let args: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into())
            .collect();
        assert_eq!(args.last().unwrap(), "app-server");
        let all = args.join(" ");
        assert!(
            all.contains(r#"developer_instructions="You are \"Mikuda\".""#),
            "{all}"
        );
        assert!(all.contains(r#"mcp_servers.mikuda.command="C:\\Mikuda\\mikuda.exe""#));
        assert!(all.contains(r#"mcp_servers.mikuda.env={MIKUDA_DOOR="123 secret"}"#));
        assert!(
            all.contains(
                r#"mcp_servers.mikuda.enabled_tools=["look","act","draw","status","job"]"#
            )
        );
        let envs: Vec<_> = command.get_envs().collect();
        assert!(
            envs.iter()
                .any(|(name, value)| name.to_str() == Some("CODEX_HOME")
                    && value.is_some_and(|v| v.to_string_lossy().ends_with("home")))
        );
        assert!(
            envs.iter()
                .any(|(name, value)| name.to_str() == Some("OPENAI_API_KEY") && value.is_none())
        );
        // Its settings switch off everything of its own.
        for needed in [
            "shell_tool = false",
            "web_search = \"disabled\"",
            "persistence = \"none\"",
            "sandbox_mode = \"read-only\"",
        ] {
            assert!(SETTINGS.contains(needed), "{needed}");
        }
    }

    #[test]
    fn only_words_and_our_tools_are_allowed_and_its_own_are_declined() {
        assert!(allowed(&json!({"type": "agentMessage"})));
        assert!(allowed(&json!({"type": "mcpToolCall", "server": "mikuda"})));
        for wrong in [
            json!({"type": "mcpToolCall", "server": "node_repl"}),
            json!({"type": "commandExecution"}),
            json!({"type": "fileChange"}),
            json!({"type": "webSearch"}),
            json!({"type": "somethingNew"}),
        ] {
            assert!(!allowed(&wrong), "{wrong}");
        }
        let no = json!({"decision": "decline"});
        assert_eq!(
            answer("item/commandExecution/requestApproval", &json!({})),
            Ok(no.clone())
        );
        assert_eq!(
            answer("item/fileChange/requestApproval", &json!({})),
            Ok(no)
        );
        assert_eq!(
            answer(
                "mcpServer/elicitation/request",
                &json!({"serverName": "other"})
            )
            .unwrap()["action"],
            "decline"
        );
        assert!(answer("item/permissions/requestApproval", &json!({})).is_err());
    }

    #[test]
    fn its_lines_are_understood() {
        assert_eq!(
            read(r#"{"id": 3, "result": {"ok": true}}"#),
            Line::Answer {
                id: 3,
                result: Ok(json!({"ok": true}))
            }
        );
        assert_eq!(
            read(r#"{"id": 4, "error": {"message": "Not logged in"}}"#),
            Line::Answer {
                id: 4,
                result: Err("Not logged in".into())
            }
        );
        assert!(matches!(
            read(r#"{"method": "turn/completed", "params": {}}"#),
            Line::Tells { .. }
        ));
        assert!(matches!(
            read(r#"{"method": "item/fileChange/requestApproval", "id": 9, "params": {}}"#),
            Line::Asks { .. }
        ));
        assert_eq!(read("not json"), Line::Other);
        assert!(in_words("401 Unauthorized").contains("signed in"));
    }

    /// What we write, line by line, to a pretend Codex.
    struct Pipe(Sender<Value>, Vec<u8>);

    impl Write for Pipe {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.1.extend(bytes);
            while let Some(at) = self.1.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.1.drain(..=at).collect();
                let _ = self.0.send(serde_json::from_slice(&line).unwrap());
            }
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// A pretend Codex that plays `script` with what we send.
    fn pretend(
        script: impl FnOnce(&Receiver<Value>, &Sender<Line>) + Send + 'static,
    ) -> (Warm, thread::JoinHandle<()>) {
        let (to_it, it_hears) = channel();
        let (it_says, lines) = channel();
        let done = thread::spawn(move || script(&it_hears, &it_says));
        let warm = Warm {
            _running: None,
            link: Link {
                input: Box::new(Pipe(to_it, Vec::new())),
                lines,
                next_id: 0,
            },
            thread: "thr_1".into(),
            about: String::new(),
            acts: true,
            turns: 0,
            _inside: None,
        };
        (warm, done)
    }

    fn tells(method: &str, params: Value) -> Line {
        Line::Tells {
            method: method.into(),
            params,
        }
    }

    fn service() -> (Arc<Pretend>, Arc<Screen>, Arc<Guard>, Arc<Service>) {
        let (desk, screen, guard) = pretend::rig();
        let service = Service::new(guard.clone(), screen.clone());
        (desk, screen, guard, service)
    }

    #[test]
    fn a_turn_streams_words_declines_its_own_and_answers() {
        let (_desk, screen, guard, service) = service();
        let ticket = guard.begin_talking().unwrap();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let keep = heard.clone();
        let (mut warm, done) = pretend(move |hears, says| {
            let start = hears.recv().unwrap();
            let id = start["id"].as_u64().unwrap();
            says.send(Line::Answer {
                id,
                result: Ok(json!({"turn": {"id": "turn_1"}})),
            })
            .unwrap();
            says.send(Line::Asks {
                id: json!(7),
                method: "item/fileChange/requestApproval".into(),
                params: json!({}),
            })
            .unwrap();
            let declined = hears.recv().unwrap();
            says.send(tells(
                "item/started",
                json!({"item": {"type": "mcpToolCall", "server": "mikuda"}}),
            ))
            .unwrap();
            says.send(tells("item/agentMessage/delta", json!({"delta": "Typed "})))
                .unwrap();
            says.send(tells("item/agentMessage/delta", json!({"delta": "hello."})))
                .unwrap();
            says.send(tells(
                "item/completed",
                json!({"item": {"type": "agentMessage", "text": "Typed hello."}}),
            ))
            .unwrap();
            says.send(tells(
                "turn/completed",
                json!({"turn": {"status": "completed"}}),
            ))
            .unwrap();
            keep.lock().unwrap().extend([start, declined]);
        });
        let mut ending = Ending::default();
        turn(
            &ForRequest {
                service: &service,
                guard: &guard,
                ticket,
            },
            &mut warm,
            "type hello",
            &mut ending,
        )
        .unwrap();
        done.join().unwrap();
        assert!(ending.finished);
        assert_eq!(ending.answer, "Typed hello.");
        assert_eq!(ending.replies, 2);
        assert!(screen.said.lock().unwrap().contains(&"Typed hello.".into()));
        let heard = heard.lock().unwrap();
        assert_eq!(heard[0]["method"], "turn/start");
        assert_eq!(heard[0]["params"]["threadId"], "thr_1");
        assert_eq!(heard[0]["params"]["input"][0]["text"], "type hello");
        assert_eq!(heard[1]["id"], 7);
        assert_eq!(heard[1]["result"]["decision"], "decline");
    }

    #[test]
    fn a_tool_of_its_own_stops_the_turn() {
        let (_desk, _screen, guard, service) = service();
        let ticket = guard.begin_talking().unwrap();
        let heard = Arc::new(Mutex::new(Value::Null));
        let keep = heard.clone();
        let (mut warm, done) = pretend(move |hears, says| {
            let id = hears.recv().unwrap()["id"].as_u64().unwrap();
            says.send(Line::Answer {
                id,
                result: Ok(json!({"turn": {"id": "turn_1"}})),
            })
            .unwrap();
            says.send(tells(
                "item/started",
                json!({"item": {"type": "commandExecution", "command": "dir"}}),
            ))
            .unwrap();
            *keep.lock().unwrap() = hears.recv().unwrap();
        });
        let mut ending = Ending::default();
        let result = turn(
            &ForRequest {
                service: &service,
                guard: &guard,
                ticket,
            },
            &mut warm,
            "list files",
            &mut ending,
        );
        done.join().unwrap();
        assert!(result.unwrap_err().contains("tool of its own"));
        assert!(!ending.finished);
        let interrupt = heard.lock().unwrap();
        assert_eq!(interrupt["method"], "turn/interrupt");
        assert_eq!(interrupt["params"]["turnId"], "turn_1");
    }

    #[test]
    fn stopping_ends_a_silent_turn_at_once() {
        let (_desk, _screen, guard, service) = service();
        let ticket = guard.begin_talking().unwrap();
        let (mut warm, done) = pretend(move |hears, says| {
            let id = hears.recv().unwrap()["id"].as_u64().unwrap();
            says.send(Line::Answer {
                id,
                result: Ok(json!({"turn": {"id": "turn_1"}})),
            })
            .unwrap();
            // Then silence, until we are gone.
            while hears.recv().is_ok() {}
        });
        let stopper = guard.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            stopper.stop();
        });
        let start = Instant::now();
        let mut ending = Ending::default();
        turn(
            &ForRequest {
                service: &service,
                guard: &guard,
                ticket,
            },
            &mut warm,
            "wait",
            &mut ending,
        )
        .unwrap();
        assert!(!ending.finished);
        assert!(start.elapsed() < Duration::from_secs(2));
        drop(warm);
        done.join().unwrap();
    }

    #[test]
    fn a_failed_turn_is_plain_words() {
        let (_desk, _screen, guard, service) = service();
        let ticket = guard.begin_talking().unwrap();
        let (mut warm, done) = pretend(move |hears, says| {
            let id = hears.recv().unwrap()["id"].as_u64().unwrap();
            says.send(Line::Answer {
                id,
                result: Ok(json!({"turn": {"id": "turn_1"}})),
            })
            .unwrap();
            says.send(tells(
                "turn/completed",
                json!({"turn": {"status": "failed", "error": {"message": "usage limit reached"}}}),
            ))
            .unwrap();
        });
        let mut ending = Ending::default();
        let why = turn(
            &ForRequest {
                service: &service,
                guard: &guard,
                ticket,
            },
            &mut warm,
            "hi",
            &mut ending,
        )
        .unwrap_err();
        done.join().unwrap();
        assert!(why.contains("limit"), "{why}");
    }
}
