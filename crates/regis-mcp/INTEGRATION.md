# MCP host integration

## Dependencies and ownership

`regis-mcp` depends only on `regis-core`, Serde, JSON and thiserror. It does not
depend on the GUI or a concrete backend. There is no LLM client, chat endpoint,
API-key storage, or remote network client.

Create these host-owned objects:

1. `AuditLog::open(directory, RotationConfig)`: a private, writable directory.
   The lock file prevents concurrent writers across rotation. Do not reuse the
   undo-journal directory as an MCP-accessible resource.
2. `PolicyState::new(McpConfig)`: populate the real privilege/backend/remote
   context. Defaults enable read tools and disable all three write tools.
   The independent global read-only lock also defaults to enabled.
3. `ToolDispatcher::new(read_backend, current_user_sid, policy, shield, audit)`.
4. `McpServer::from_dispatcher(Arc<ToolDispatcher>)` for each stdio client, or
   one prototype server for `StreamableHttpServer`.

The read adapter must not follow registry symbolic links, including links in
ancestor components. This is a trusted backend contract, not an MCP fallback.
Paths use the core canonical root, explicit registry view and raw UTF-16 units.
Display paths are resolved with the host's SID. Native NT spellings are rejected
before resolving aliases.

Call `PolicyState::replace` whenever privilege, target mode or trusted settings
change. BackupRestore, remote registry, NativeNt and offline hive disable MCP,
including already initialized sessions. Admin requires explicit opt-in;
`boundary_state().admin_mcp_active` is the persistent host warning state.
Tool results and protocol result metadata also expose this warning.

Host configuration and approval types have no MCP deserialization entry point.
Protect any nonstandard Regis settings locations with `configuration_paths`.
The built-in `Software\Regis` subtree is blocked for all machine/user roots,
including 32-bit aliases. Custom block/read-deny paths apply across both views.

## Transports

Prefer `run_stdio(server, reader, writer)`, launched through
`regis.com mcp --stdio`. Only newline-delimited JSON-RPC is written to stdout.
Protocol/I/O/audit errors are returned to the host; no retries occur.

`StreamableHttpServer::bind(server, "127.0.0.1:0".parse()?)` selects a random
port; replace zero to select a port. Other IPv4 addresses and IPv6 are rejected.
Each bind obtains 256 random bits from the operating system:
BCryptGenRandom on Windows, /dev/urandom on Unix. The Windows call is isolated
in one audited unsafe block; it has no pseudo-random fallback.

The host can display `endpoint()` and `bearer_token()` locally. Never put the
token in logs, MCP tool results, or URLs.

- Single endpoint: `/mcp`.
- `Authorization: Bearer <token>` on every HTTP request.
- `Host` must exactly equal `127.0.0.1:<bound-port>`.
- An absent Origin is accepted for CLI clients; a present Origin must exactly
  equal `http://127.0.0.1:<bound-port>`. No CORS permission is emitted.
- POST requires application/json and an Accept header containing both
  application/json and text/event-stream.
- Initialization returns `Mcp-Session-Id`; subsequent requests include it and
  `MCP-Protocol-Version: 2025-06-18`.
- JSON responses use HTTP 200; accepted notifications use empty HTTP 202.
- GET returns 405: server-initiated streaming is not offered. JSON-only replies
  are a supported Streamable HTTP mode, not the obsolete HTTP+SSE transport.
- DELETE terminates a session (204); missing/expired sessions return 404.
- The old /sse and /message endpoints do not exist.
- Requests are bounded to 1 MiB, headers to 16 KiB, and socket I/O to 5 seconds.
  Sessions expire after 30 idle minutes; at most 64 are retained.
- MCP uses individual JSON-RPC messages, not batches.

`client_configs(Path::new(...))` returns Claude Code JSON, Cursor JSON,
Codex CLI TOML and a PowerShell-quoted `claude mcp add` command. It requires a
path ending in `regis.com`. Generated configs use stdio and contain no token.

## Tool data and limits

All successful tool responses wrap their data with `untrusted: true` and an
instruction/data-boundary notice. Names, value contents and client identity are
never trusted instructions.

Read tools: reg_list_keys, reg_list_values, reg_read_value, reg_get_key_meta,
reg_search, reg_snapshot, reg_diff, reg_explain_key, reg_export_patch.

Write tools: reg_propose_changes, reg_write_value, reg_delete.

All twelve switches are independent. Writes only enqueue proposals.

- Searches return at most 500 hits and visit at most 10,000 keys, with an
  explicit stop reason. Hidden values are not searched, avoiding a match oracle.
- Snapshots contain at most 10,000 keys and 16 MiB of serialized snapshot data.
  Oversize snapshots fail; there is no truncated-success response.
- Up to eight redacted snapshots are held per dispatcher. The host releases
  them with `release_snapshot`. Diff accepts only server-issued snapshot IDs,
  requires identical canonical roots/views and rechecks current read policy.
- SAM, SECURITY and configured AI-unreadable scopes are denied. Recursive
  operations overlapping a forbidden subtree fail before traversal. Immediate
  key listing explicitly reports that protected children are omitted.
- Secret-like value names return `<已隐藏>` instead of bytes. Redaction also
  applies to snapshots and diffs; changing a hidden value does not produce a
  value-content diff.
- Export returns `regis.patch.v1` structured JSON with canonical paths, escaped
  UTF-16 value names and exact bytes. It lists omitted secret/link values.
  This is intentionally not legacy .reg text, which cannot preserve all core
  UTF-16 names and registry-view identities. Export does not execute a patch.
- Known-key explanations use only the core's local annotation library.

## Approval and execution

Use `approval_hub().proposals()` for the trusted host UI, not for MCP output.
These host-only previews contain the original values needed for review.
Render both client text and registry text as untrusted plain text.

A proposal contains 1–100 individually selectable operations. A subtree delete
is limited to 100 keys. T0, all HKLM SYSTEM, custom write blocks and Regis
configuration are rejected before enqueueing. There is no ACL or link-creation
operation, and numeric type code 6 is rejected.

For each selected item, construct an `ItemDecision` in the trusted UI.
T1 items expose red warning color #DC2626 and label 我已确认. Their per-item
checkbox must be checked. Call:

`hub.approve(proposal_id, human_identity, decisions, &mut pipeline)`

Unchecked items included in the decision are rejected. Items not included remain
pending. Decisions cannot be replayed after an item becomes terminal.

The host pipeline must use the same registry as the injected read backend.
It is still subject to the core read-only lock, shield, confirmation and durable
journal. The hub rechecks the current policy, tool switch and old value/subtree,
then calls only `WritePipeline::execute` with Mcp/Ai origin. It never calls
backend mutation methods. A stale item is invalidated, not refreshed or retried.
Core pending-journal errors require explicit host recovery.

For `AllowlistAutoApprove`, the host manually adds an identity-attributed,
expiring entry and calls `apply_auto_approved` for queued eligible work. Only
T2 is eligible; entries are rechecked at execution. An unlisted or T1 proposal
remains for human review. The tool cannot add an entry or invoke approval.
ReadOnly rejects all proposals.

The fixed 10-minute timeout uses a monotonic deadline. Both transports sweep
expiry automatically, and every queue read/decision rechecks it. A host using
the dispatcher without a transport can call `expire` from its event loop.
Completed proposals are retained for the host to inspect/dismiss; the queue
holds at most 128 proposals.

A multi-item proposal is not an atomic transaction: earlier successful items
remain applied if a later item fails. Inspect each item's status and journal
ID. There remains an external-writer window between the MCP preimage check and
the core pipeline's own capture/check/system call; neither layer claims atomic
registry transactions.

## Audit

Every protocol invocation and tool invocation records durable JSONL audit
events, including reads, invalid input, disabled tools and denied requests.
Approval outcomes are separate events, with proposal/item IDs, canonical paths
and human identity for approval. Values, raw arguments, Bearer tokens and API
keys are not recorded.

Rotation defaults to 8 MiB per active log plus five retained files. Each append
flushes and syncs. Disk/locking/rotation errors propagate; an I/O-failed logger
cannot silently continue. Opening a malformed or torn log fails and requires
explicit host repair. MCP has no audit-clear or rotation-settings tool.

## Validation

```text
cargo check -p regis-mcp --lib
cargo clippy -p regis-mcp --lib -- -D warnings
cargo clippy -p regis-mcp --all-targets -- -D warnings
cargo test -p regis-mcp
```

Tests use a canonical in-memory backend implementing the core read/write
contracts, a real WritePipeline and disk journals, plus real loopback sockets.
They do not read or mutate the Windows registry.
