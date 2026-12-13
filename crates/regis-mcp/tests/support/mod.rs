use regis_core::{
    CanonicalPath, CanonicalRoot, RegBackend, RegError, RegReadBackend, RegResult, RegValueData,
    RegView,
    backend::{CanonicalKeyNode, RestoreCapabilities},
    model::{AclSummary, KeyMeta, TargetStatus, UndoLossReport},
    shield::Shield,
    tx::{CapturedState, KeyImage, RawValue},
};
use regis_mcp::{AuditLog, McpConfig, McpServer, PolicyState, RotationConfig, ToolDispatcher};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

pub struct Directory(pub PathBuf);
impl Directory {
    pub fn new() -> Self {
        let directory = std::env::temp_dir().join(format!(
            "regis-mcp-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&directory).unwrap();
        Self(directory)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[derive(Default)]
pub struct MemoryBackend {
    pub keys: Mutex<BTreeMap<CanonicalPath, KeyImage>>,
    pub reads: Mutex<Vec<CanonicalPath>>,
    pub fail_reads: AtomicBool,
    pub fail_writes: AtomicBool,
    pub writes: AtomicUsize,
}

pub fn path() -> CanonicalPath {
    user_path(r"Software\Acme")
}
pub fn user_path(text: &str) -> CanonicalPath {
    CanonicalPath::new(
        CanonicalRoot::Hku("S-1-5-21-test".into()),
        RegView::Bits64,
        units(text),
    )
    .unwrap()
}
pub fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}
pub fn raw(name: &str, value: u32) -> RawValue {
    RawValue {
        name: units(name),
        data: RegValueData::Dword(value),
    }
}

impl MemoryBackend {
    pub fn seeded() -> Arc<Self> {
        let backend = Arc::new(Self::default());
        for name in ["", "Software", r"Software\Acme", r"Software\Acme\Child"] {
            backend.insert(user_path(name), vec![]);
        }
        backend.insert(
            path(),
            vec![
                raw("Count", 1),
                RawValue {
                    name: vec![],
                    data: RegValueData::string("default"),
                },
            ],
        );
        backend.insert(
            user_path(r"Software\Acme\Child"),
            vec![RawValue {
                name: units("Greeting"),
                data: RegValueData::string("hello world"),
            }],
        );
        backend
    }
    pub fn insert(&self, path: CanonicalPath, values: Vec<RawValue>) {
        self.keys.lock().unwrap().insert(
            path.clone(),
            KeyImage {
                path,
                values,
                acl: Some(vec![1]),
                last_write_time: Some(100),
                class_name: vec![],
            },
        );
    }
    fn read(&self, path: &CanonicalPath) -> RegResult<()> {
        self.reads.lock().unwrap().push(path.clone());
        if self.fail_reads.load(Ordering::SeqCst) {
            return Err(RegError::AccessDenied("test read denied".into()));
        }
        Ok(())
    }
    fn write(&self) -> RegResult<()> {
        if self.fail_writes.load(Ordering::SeqCst) {
            return Err(RegError::AccessDenied("test write denied".into()));
        }
        self.writes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

fn key<'a>(
    keys: &'a BTreeMap<CanonicalPath, KeyImage>,
    path: &CanonicalPath,
) -> RegResult<&'a KeyImage> {
    keys.get(path)
        .ok_or_else(|| RegError::NotFound(path.to_string()))
}
fn meta(keys: &BTreeMap<CanonicalPath, KeyImage>, path: &CanonicalPath) -> RegResult<KeyMeta> {
    let key = key(keys, path)?;
    Ok(KeyMeta {
        subkey_count: keys
            .keys()
            .filter(|p| p.parent().as_ref() == Some(path))
            .count() as u32,
        value_count: key.values.len() as u32,
        last_write_filetime: key.last_write_time.unwrap(),
        class_name: key.class_name.clone(),
    })
}
fn name_key(name: &[u16]) -> CanonicalPath {
    CanonicalPath {
        root: CanonicalRoot::Hklm,
        view: RegView::Bits64,
        subkey: name.to_vec(),
    }
}

impl RegReadBackend for MemoryBackend {
    fn list_subkeys(&self, path: &CanonicalPath) -> RegResult<Vec<CanonicalKeyNode>> {
        self.read(path)?;
        let keys = self.keys.lock().unwrap();
        key(&keys, path)?;
        let mut counts = BTreeMap::<CanonicalPath, u32>::new();
        for child in keys.keys() {
            if let Some(parent) = child.parent() {
                *counts.entry(parent).or_default() += 1;
            }
        }
        keys.values()
            .filter(|key| key.path.parent().as_ref() == Some(path))
            .map(|key| {
                Ok(CanonicalKeyNode {
                    path: key.path.clone(),
                    meta: KeyMeta {
                        subkey_count: counts.get(&key.path).copied().unwrap_or(0),
                        value_count: key.values.len() as u32,
                        last_write_filetime: key.last_write_time.unwrap(),
                        class_name: key.class_name.clone(),
                    },
                })
            })
            .collect()
    }
    fn list_values(&self, path: &CanonicalPath) -> RegResult<Vec<RawValue>> {
        self.read(path)?;
        Ok(key(&self.keys.lock().unwrap(), path)?.values.clone())
    }
    fn get_key_meta(&self, path: &CanonicalPath) -> RegResult<KeyMeta> {
        self.read(path)?;
        meta(&self.keys.lock().unwrap(), path)
    }
    fn read_value(&self, path: &CanonicalPath, name: &[u16]) -> RegResult<RawValue> {
        self.read(path)?;
        key(&self.keys.lock().unwrap(), path)?
            .values
            .iter()
            .find(|v| name_key(&v.name) == name_key(name))
            .cloned()
            .ok_or_else(|| RegError::NotFound("value".into()))
    }
    fn read_acl(&self, _: &CanonicalPath) -> RegResult<AclSummary> {
        Err(RegError::Unsupported("not exposed by MCP".into()))
    }
}

impl RegBackend for MemoryBackend {
    fn target_status(&self, path: &CanonicalPath) -> RegResult<TargetStatus> {
        self.read(path)?;
        Ok(if self.keys.lock().unwrap().contains_key(path) {
            TargetStatus::Exists
        } else {
            TargetStatus::Missing
        })
    }
    fn capture(&self, roots: &[CanonicalPath]) -> RegResult<CapturedState> {
        let mut state = CapturedState {
            roots: roots.to_vec(),
            keys: self
                .keys
                .lock()
                .unwrap()
                .values()
                .filter(|k| roots.iter().any(|r| k.path.is_within(r)))
                .cloned()
                .collect(),
            losses: UndoLossReport::default(),
        };
        state.normalize()?;
        Ok(state)
    }
    fn restore_capabilities(&self) -> RestoreCapabilities {
        RestoreCapabilities {
            acl: true,
            last_write_time: true,
        }
    }
    fn set_value(&self, path: &CanonicalPath, value: &RawValue) -> RegResult<()> {
        self.write()?;
        let mut keys = self.keys.lock().unwrap();
        let key = keys
            .get_mut(path)
            .ok_or_else(|| RegError::NotFound(path.to_string()))?;
        key.values
            .retain(|v| name_key(&v.name) != name_key(&value.name));
        key.values.push(value.clone());
        key.last_write_time = Some(key.last_write_time.unwrap() + 1);
        Ok(())
    }
    fn delete_value(&self, path: &CanonicalPath, name: &[u16]) -> RegResult<()> {
        self.write()?;
        let mut keys = self.keys.lock().unwrap();
        let key = keys
            .get_mut(path)
            .ok_or_else(|| RegError::NotFound(path.to_string()))?;
        let count = key.values.len();
        key.values.retain(|v| name_key(&v.name) != name_key(name));
        if key.values.len() == count {
            return Err(RegError::NotFound("value".into()));
        }
        key.last_write_time = Some(key.last_write_time.unwrap() + 1);
        Ok(())
    }
    fn create_key(&self, path: &CanonicalPath) -> RegResult<()> {
        self.write()?;
        if !path
            .parent()
            .is_some_and(|p| self.keys.lock().unwrap().contains_key(&p))
        {
            return Err(RegError::NotFound("parent".into()));
        }
        self.insert(path.clone(), vec![]);
        Ok(())
    }
    fn delete_key_tree(&self, path: &CanonicalPath) -> RegResult<()> {
        self.write()?;
        let mut keys = self.keys.lock().unwrap();
        key(&keys, path)?;
        keys.retain(|p, _| !p.is_within(path));
        Ok(())
    }
    fn rename_key(&self, _: &CanonicalPath, _: &CanonicalPath) -> RegResult<()> {
        Err(RegError::Unsupported("not an MCP tool".into()))
    }
    fn restore(&self, state: &CapturedState) -> RegResult<()> {
        self.write()?;
        let mut keys = self.keys.lock().unwrap();
        keys.retain(|p, _| !state.roots.iter().any(|r| p.is_within(r)));
        keys.extend(state.keys.iter().map(|k| (k.path.clone(), k.clone())));
        Ok(())
    }
}

pub struct Fixture {
    pub server: Arc<McpServer>,
    pub tools: Arc<ToolDispatcher>,
    pub policy: Arc<PolicyState>,
    pub backend: Arc<MemoryBackend>,
    pub directory: Directory,
}
impl Fixture {
    pub fn new(config: McpConfig) -> Self {
        let backend = MemoryBackend::seeded();
        let directory = Directory::new();
        let audit =
            Arc::new(AuditLog::open(directory.0.join("audit"), RotationConfig::default()).unwrap());
        let policy = Arc::new(PolicyState::new(config).unwrap());
        let tools = Arc::new(ToolDispatcher::new(
            backend.clone(),
            "S-1-5-21-test".into(),
            policy.clone(),
            Shield::new(),
            audit.clone(),
        ));
        let server = Arc::new(McpServer::from_dispatcher(tools.clone()));
        Self {
            backend,
            directory,
            policy,
            tools,
            server,
        }
    }
    pub fn execute(&self, name: &str, arguments: Value) -> regis_mcp::McpResult<Value> {
        self.tools
            .execute("test-client", name, arguments)
            .map(|result| {
                assert_eq!(result["untrusted"], true);
                result["data"].clone()
            })
    }
    pub fn propose(&self, name: &str, arguments: Value) -> u64 {
        self.execute(name, arguments).unwrap()["proposal_id"]
            .as_u64()
            .unwrap()
    }
    pub fn audit_entries(&self) -> Vec<regis_mcp::McpAuditEntry> {
        fs::read_to_string(self.directory.0.join("audit/mcp.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}
pub fn writable() -> McpConfig {
    let mut config = McpConfig {
        read_only: false,
        ..McpConfig::default()
    };
    config.tools.reg_write_value = true;
    config.tools.reg_delete = true;
    config.tools.reg_propose_changes = true;
    config
}
pub fn initialize(client: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": regis_mcp::protocol::PROTOCOL_VERSION,
        "capabilities": {}, "clientInfo": {"name": client, "version": "1"}
    }})
}
pub fn initialized() -> Value {
    json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
}
pub fn ready(server: &McpServer) {
    assert!(
        server
            .handle_value(initialize("test"))
            .unwrap()
            .unwrap()
            .get("error")
            .is_none()
    );
    assert!(server.handle_value(initialized()).unwrap().is_none());
}
pub fn call(name: &str, arguments: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": name, "arguments": arguments}})
}
pub fn write_args(name: &str, number: u32) -> Value {
    json!({"path": path(), "value_name": name, "type_code": 4, "bytes": number.to_le_bytes()})
}
