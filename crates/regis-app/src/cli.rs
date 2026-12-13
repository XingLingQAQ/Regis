use crate::reg_file::parse as parse_reg;
use crate::{AppError, AppResult, journal::WriteSession, reader::DisplayReader};
use regis_core::{
    RegPath,
    model::ExpertMode,
    pipeline::{CallerKind, Origin},
    reg_format::{RegDocument, RegOperation},
    shield::{RiskTier, Shield},
    tx::WriteOperation,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    io::{IsTerminal, Write},
    path::PathBuf,
};

pub const HELP: &str = r#"Regis — Windows registry editor
Usage: regis.com [--json] [--read-only] [--yes] [--allow-critical] <command>
  jump <path> [/v <value>]
  query <path>
  export <path> <file.reg>
  import <file.reg> [--dry-run]
  diff <before.reg|snapshot.json> <after.reg|snapshot.json>
  lint <file.reg>
  snapshot <path> <file.json>
  mcp --stdio
  --recover-regedit
  --help | --version
No command opens the GUI. regis.portable keeps data beside the executable.
Writes require --yes; critical writes also require --allow-critical and a human terminal.
Legacy /s <file>, /e <file> <path>, /a <file> <path>, /m are accepted.
MCP: loopback Streamable HTTP /mcp; standalone stdio is read-only.
"#;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GuiOptions {
    pub path: Option<RegPath>,
    pub value: Option<String>,
    pub tabs: Vec<String>,
    pub tab_views: Vec<regis_core::RegView>,
    pub active_tab: Option<usize>,
    pub selected_name: Option<String>,
    pub original_sid: Option<String>,
    pub read_only: bool,
    pub data_directory: Option<PathBuf>,
    pub wait_pid: Option<u32>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Gui(GuiOptions),
    Query(String),
    Export(String, PathBuf),
    Import(PathBuf),
    Diff(PathBuf, PathBuf),
    Lint(PathBuf),
    Snapshot(String, PathBuf),
    McpStdio,
    RecoverRegedit,
    Help,
    Version,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub json: bool,
    pub yes: bool,
    pub allow_critical: bool,
    pub read_only: bool,
    pub dry_run: bool,
    pub ansi_export: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invocation {
    pub command: Command,
    pub flags: Flags,
}

pub fn parse(args: impl IntoIterator<Item = impl Into<OsString>>) -> AppResult<Invocation> {
    parse_with_format(args).0
}

/// On errors, only flags consumed by the parser can select the diagnostic format.
pub fn parse_with_format(
    args: impl IntoIterator<Item = impl Into<OsString>>,
) -> (AppResult<Invocation>, bool) {
    let mut flags = Flags::default();
    let parsed = parse_inner(args, &mut flags);
    (parsed, flags.json)
}

fn parse_inner(
    args: impl IntoIterator<Item = impl Into<OsString>>,
    flags: &mut Flags,
) -> AppResult<Invocation> {
    let mut gui = GuiOptions::default();
    let mut positional = vec![];
    let mut args = args.into_iter().map(Into::into);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--json") => flags.json = true,
            Some("--yes") => flags.yes = true,
            Some("--allow-critical") => flags.allow_critical = true,
            Some("--read-only") => {
                flags.read_only = true;
                gui.read_only = true;
            }
            Some("--dry-run") => flags.dry_run = true,
            Some("--data-directory") => {
                gui.data_directory = Some(args.next().ok_or_else(usage)?.into())
            }
            Some("--wait-pid") => {
                gui.wait_pid = Some(
                    text(args.next().ok_or_else(usage)?)?
                        .parse()
                        .map_err(|_| usage())?,
                )
            }
            Some("--original-sid") => {
                gui.original_sid = Some(text(args.next().ok_or_else(usage)?)?)
            }
            Some("--tab") => gui.tabs.push(text(args.next().ok_or_else(usage)?)?),
            Some("--tab-view") => {
                gui.tab_views
                    .push(match text(args.next().ok_or_else(usage)?)?.as_str() {
                        "32" => regis_core::RegView::Bits32,
                        "64" => regis_core::RegView::Bits64,
                        _ => return Err(usage()),
                    })
            }
            Some("--active-tab") => {
                gui.active_tab = Some(
                    text(args.next().ok_or_else(usage)?)?
                        .parse()
                        .map_err(|_| usage())?,
                );
            }
            Some("--selected-name") => {
                gui.selected_name = Some(text(args.next().ok_or_else(usage)?)?)
            }
            Some("--") => {
                positional.extend(args);
                break;
            }
            Some("/v" | "/V") if positional.first().is_some_and(|p: &OsString| p == "jump") => {
                positional.push("/v".into());
                positional.push(args.next().ok_or_else(usage)?);
            }
            _ => positional.push(arg),
        }
    }
    if positional.first().is_some_and(|p| {
        std::path::Path::new(p)
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("regedit.exe"))
    }) {
        positional.remove(0);
    }
    if positional
        .first()
        .is_some_and(|p| p.eq_ignore_ascii_case("/m"))
        && positional.len() > 1
    {
        positional.remove(0);
    }
    if (!gui.tab_views.is_empty() && gui.tab_views.len() != gui.tabs.len())
        || gui.active_tab.is_some_and(|i| i >= gui.tabs.len())
        || gui.selected_name.is_some() && gui.active_tab.is_none()
        || (!positional.is_empty() && (gui.active_tab.is_some() || !gui.tab_views.is_empty()))
    {
        return Err(usage());
    }
    let gui_only = gui.original_sid.is_some()
        || !gui.tabs.is_empty()
        || gui.data_directory.is_some()
        || gui.wait_pid.is_some();
    let arg = |i: usize| text(positional[i].clone());
    let command = if positional.is_empty() {
        Command::Gui(gui)
    } else {
        match (arg(0)?.as_str(), positional.len()) {
            ("--help" | "-h", 1) => Command::Help,
            ("--version" | "-V", 1) => Command::Version,
            ("--recover-regedit", 1) => Command::RecoverRegedit,
            ("query", 2) => Command::Query(arg(1)?),
            ("export", 3) => Command::Export(arg(1)?, positional[2].clone().into()),
            ("import", 2) => Command::Import(positional[1].clone().into()),
            ("/s" | "/S", 2) => {
                flags.yes = true;
                Command::Import(positional[1].clone().into())
            }
            ("/e" | "/E" | "/a" | "/A", 3) => {
                flags.ansi_export = arg(0)?.eq_ignore_ascii_case("/a");
                Command::Export(arg(2)?, positional[1].clone().into())
            }
            ("/m" | "/M", 1) => Command::Gui(gui),
            ("diff", 3) => {
                Command::Diff(positional[1].clone().into(), positional[2].clone().into())
            }
            ("lint", 2) => Command::Lint(positional[1].clone().into()),
            ("snapshot", 3) => Command::Snapshot(arg(1)?, positional[2].clone().into()),
            ("mcp", 2) if arg(1)? == "--stdio" => Command::McpStdio,
            ("jump", 2 | 4) => {
                gui.path = Some(RegPath::parse(&arg(1)?)?);
                if positional.len() == 4 {
                    if arg(2)? != "/v" {
                        return Err(usage());
                    }
                    gui.value = Some(arg(3)?);
                }
                Command::Gui(gui)
            }
            _ => return Err(usage()),
        }
    };
    if (gui_only && !matches!(command, Command::Gui(_)))
        || (flags.dry_run && !matches!(command, Command::Import(_)))
    {
        return Err(usage());
    }
    Ok(Invocation {
        command,
        flags: flags.clone(),
    })
}
fn text(value: OsString) -> AppResult<String> {
    value.into_string().map_err(|_| {
        AppError::Usage("Registry arguments must use valid Unicode display escapes".into())
    })
}
fn usage() -> AppError {
    AppError::Usage("Invalid arguments. Use regis.com --help.".into())
}

pub fn run(invocation: Invocation, mut output: impl Write) -> AppResult<u8> {
    let Invocation { command, flags } = invocation;
    if flags.dry_run && !matches!(command, Command::Import(_)) {
        return Err(usage());
    }
    match command {
        Command::Help => output.write_all(HELP.as_bytes())?,
        Command::Version => writeln!(output, "Regis {}", env!("CARGO_PKG_VERSION"))?,
        Command::Diff(a, b) => {
            let a = std::fs::read(a)?;
            let b = std::fs::read(b)?;
            let is_snapshot =
                |bytes: &[u8]| bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{');
            let result = if is_snapshot(&a) && is_snapshot(&b) {
                let a = serde_json::from_slice(&a)?;
                let b = serde_json::from_slice(&b)?;
                serde_json::to_value(regis_backend::overlay::diff_states(&a, &b)?)?
            } else {
                diff_documents(&parse_reg(&a)?, &parse_reg(&b)?)
            };
            write_json(&mut output, &result)?;
        }
        Command::Lint(file) => {
            let report = lint_bytes(&std::fs::read(file)?);
            write_json(&mut output, &report)?;
            return Ok(u8::from(report["ok"] != true));
        }
        Command::Gui(options) => {
            #[cfg(windows)]
            crate::gui::run(options)?;
            #[cfg(not(windows))]
            {
                let _ = options;
                return Err(AppError::Operation("GUI requires Windows".into()));
            }
        }
        Command::McpStdio => crate::stdio::run_read_only(output, flags.read_only)?,
        Command::Query(path) => return run_registry(RegistryCommand::Query(path), flags, output),
        Command::Export(path, file) => {
            return run_registry(RegistryCommand::Export(path, file), flags, output);
        }
        Command::Snapshot(path, file) => {
            return run_registry(RegistryCommand::Snapshot(path, file), flags, output);
        }
        Command::Import(file) => return run_registry(RegistryCommand::Import(file), flags, output),
        Command::RecoverRegedit => {
            return run_registry(RegistryCommand::RecoverRegedit, flags, output);
        }
    }
    Ok(0)
}

enum RegistryCommand {
    Query(String),
    Export(String, PathBuf),
    Snapshot(String, PathBuf),
    Import(PathBuf),
    RecoverRegedit,
}

fn run_registry(command: RegistryCommand, flags: Flags, mut output: impl Write) -> AppResult<u8> {
    let router = crate::platform::system_backend()?;
    let sid = crate::platform::current_sid()?;
    let directory = crate::platform::data_directory(&std::env::current_exe()?)?;
    let reader = DisplayReader::new(router.current()?, sid.clone());
    match command {
        RegistryCommand::Query(path) => {
            let path = reader.resolve(&RegPath::parse(&path)?)?;
            let data = json!({"path": path, "values": reader.raw.list_values(&path)?, "keys": reader.raw.list_subkeys(&path)?});
            if flags.json {
                write_json(&mut output, &data)?;
            } else {
                writeln!(output, "{data:#}")?;
            }
        }
        RegistryCommand::Export(path, file) => {
            let snapshot = reader.snapshot_subtree(&RegPath::parse(&path)?)?;
            let document = snapshot.to_document();
            let bytes = if flags.ansi_export {
                crate::reg_file::export_ansi(&document)?
            } else {
                regis_core::reg_format::export_reg_v5_utf16(&document)?
            };
            std::fs::write(&file, bytes)?;
            if flags.json {
                write_json(&mut output, &json!({"exported": file}))?;
            }
        }
        RegistryCommand::Snapshot(path, file) => {
            let path = reader.resolve(&RegPath::parse(&path)?)?;
            let captured = regis_backend::capture::capture_read(
                reader.raw.as_ref(),
                &[path],
                &regis_backend::CancellationToken::new(),
            )?;
            std::fs::write(&file, serde_json::to_vec_pretty(&captured)?)?;
            if flags.json {
                write_json(
                    &mut output,
                    &json!({"snapshot": file, "keys": captured.keys.len()}),
                )?;
            }
        }
        RegistryCommand::Import(file) => {
            let document = parse_reg(&std::fs::read(file)?)?;
            if flags.dry_run {
                let overlay = regis_backend::OverlayBackend::new(reader.raw.clone());
                let scratch = Scratch::new()?;
                let mut session = WriteSession::open(&overlay, sid, &scratch.0)?;
                apply_document(&reader, &mut session, &document, &flags, true)?;
                write_json(&mut output, &serde_json::to_value(overlay.diff()?)?)?;
            } else {
                let mut session =
                    WriteSession::open(router.as_ref(), sid, &directory.join("journal"))?;
                let ids = apply_document_ids(&reader, &mut session, &document, &flags, false)?;
                write_json(
                    &mut output,
                    &json!({"applied": ids.len(), "journal_ids": ids}),
                )?;
            }
        }
        RegistryCommand::RecoverRegedit => {
            let mut session = WriteSession::open(router.as_ref(), sid, &directory.join("journal"))?;
            authorize_cli(&mut session, &flags, false)?;
            let operation = WriteOperation::DeleteValue {
                path: reader.resolve(&RegPath::parse(r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\regedit.exe")?)?,
                name: "Debugger".encode_utf16().collect(),
            };
            execute_cli(&mut session, operation, CallerKind::Cli)?;
            write_json(&mut output, &json!({"regedit_restored": true}))?;
        }
    }
    Ok(0)
}
pub fn apply_document(
    reader: &DisplayReader,
    session: &mut WriteSession<'_>,
    document: &RegDocument,
    flags: &Flags,
    rehearsal: bool,
) -> AppResult<()> {
    apply_document_ids(reader, session, document, flags, rehearsal).map(|_| ())
}

pub fn apply_document_ids(
    reader: &DisplayReader,
    session: &mut WriteSession<'_>,
    document: &RegDocument,
    flags: &Flags,
    rehearsal: bool,
) -> AppResult<Vec<u64>> {
    authorize_cli(session, flags, rehearsal)?;
    let operations = crate::import::plan(reader, document)?;
    if operations.is_empty() {
        return Ok(Vec::new());
    }
    let mut baseline = session.capture(&crate::import::roots(&operations))?;
    crate::import::preflight(&baseline, &operations)?;
    let mut ids = Vec::new();
    let total = operations.len();
    for operation in operations {
        let step = (|| -> AppResult<()> {
            let expected = crate::import::scope(&baseline, &operation)?;
            let mut context =
                crate::journal::confirmed(&operation, CallerKind::Import, session.expert, false);
            if !std::io::stdin().is_terminal() {
                context.origin = Origin::Ai;
            }
            let id = session.pipeline.execute_if_unchanged(
                operation.clone().into(),
                &context,
                &expected,
            )?;
            ids.push(id);
            session.redo.clear();
            crate::import::advance(&mut baseline, &session.pipeline.history().get(id)?.after)?;
            crate::import::refresh_parent_times(&mut baseline, reader.raw.as_ref(), &operation)?;
            Ok(())
        })();
        if let Err(error) = step {
            if ids.is_empty() {
                return Err(error);
            }
            return Err(AppError::Operation(format!(
                "Import stopped: {}/{total} committed, journal IDs {ids:?}. Check journal before retrying: {error}",
                ids.len()
            )));
        }
    }
    Ok(ids)
}
use regis_core::RegError;
fn authorize_cli(session: &mut WriteSession<'_>, flags: &Flags, rehearsal: bool) -> AppResult<()> {
    if flags.read_only {
        return Err(RegError::ReadOnlyLocked.into());
    }
    if !rehearsal && !flags.yes {
        return Err(RegError::ConfirmationRequired(
            "Pass --yes after reviewing the patch; use --dry-run to preview".into(),
        )
        .into());
    }
    session.pipeline.set_read_only(false);
    session.expert = if flags.allow_critical {
        ExpertMode::Enabled
    } else {
        ExpertMode::Disabled
    };
    Ok(())
}
fn execute_cli(
    session: &mut WriteSession<'_>,
    operation: WriteOperation,
    caller: CallerKind,
) -> AppResult<()> {
    let mut context = crate::journal::confirmed(&operation, caller, session.expert, false);
    if !std::io::stdin().is_terminal() {
        context.origin = Origin::Ai;
    }
    session.pipeline.execute(operation.into(), &context)?;
    Ok(())
}
fn write_json(output: &mut impl Write, value: &Value) -> AppResult<()> {
    serde_json::to_writer_pretty(&mut *output, value)?;
    writeln!(output)?;
    Ok(())
}
pub fn lint_bytes(bytes: &[u8]) -> Value {
    let document = match parse_reg(bytes) {
        Ok(document) => document,
        Err(e) => return json!({"ok":false,"syntax_valid":false,"error":e.to_string()}),
    };
    let resolver = regis_core::path::PathResolver {
        current_user_sid: "S-1-5-18".into(),
    };
    let mut risks = vec![];
    for operation in &document.operations {
        let mut seen = std::collections::BTreeSet::new();
        for status in [
            regis_core::model::TargetStatus::Exists,
            regis_core::model::TargetStatus::Missing,
        ] {
            match resolver.resolve(operation.path(), regis_core::RegView::Bits64, |_| {
                Ok(status)
            }) {
                Ok(path) => {
                    let risk = Shield::new().assess(&path);
                    if risk.tier != RiskTier::T2 && seen.insert(Ok(path.clone())) {
                        risks.push(json!({"path":path,"risk":risk}));
                    }
                }
                Err(e) if seen.insert(Err(e.to_string())) => {
                    risks.push(json!({"error":e.to_string()}))
                }
                Err(_) => {}
            }
        }
    }
    json!({"ok":risks.is_empty(),"syntax_valid":true,"operations":document.operations.len(),"risks":risks})
}
// Keep the most recent subtree reset independently from the surviving state:
// "delete, then recreate" is not equivalent to "ensure key exists".
type DirectiveKey = (RegPath, Option<String>, bool);
fn directives(document: &RegDocument) -> BTreeMap<DirectiveKey, RegOperation> {
    let mut result = BTreeMap::new();
    for operation in &document.operations {
        let path = operation.path().clone();
        let name = match operation {
            RegOperation::SetValue { value, .. } => Some(value.name.to_uppercase()),
            RegOperation::DeleteValue { name, .. } => Some(name.to_uppercase()),
            RegOperation::DeleteKey { .. } => {
                result.retain(|(p, _, _): &DirectiveKey, _| !p.is_within(&path));
                None
            }
            RegOperation::CreateKey { .. } => None,
        };
        let reset = matches!(operation, RegOperation::DeleteKey { .. });
        result.insert((path, name, reset), operation.clone());
    }
    result
}
pub fn diff_documents(before: &RegDocument, after: &RegDocument) -> Value {
    let before = directives(before);
    let after = directives(after);
    let keys: std::collections::BTreeSet<_> = before.keys().chain(after.keys()).collect();
    let changes: Vec<_> = keys.into_iter().filter_map(|key| {
        let a = before.get(key); let b = after.get(key);
        let same = match (a,b) {
            (Some(RegOperation::SetValue { value:a,.. }),Some(RegOperation::SetValue { value:b,.. })) => a.data.same_bytes(&b.data),
            _ => a == b,
        };
        if same { return None; }
        Some(json!({"path":key.0,"value_name":key.1,"kind":if a.is_none() {"added"} else if b.is_none() {"deleted"} else {"modified"},"before":a,"after":b}))
    }).collect();
    json!({"changes":changes})
}
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> AppResult<Self> {
        let id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(std::io::Error::other)?
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("regis-rehearsal-{}-{id}", std::process::id()));
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            eprintln!("Rehearsal cleanup: {e}");
        }
    }
}
