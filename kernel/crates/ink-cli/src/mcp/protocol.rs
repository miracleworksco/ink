//! The MCP handshake, MCP 2.0 (`2026-07-28`) stateless discovery, and JSON-RPC envelopes.

use serde_json::{Value as J, json};
use std::path::Path;

/// MCP 2.0 stateless specification revision.
pub const VERSION_2026: &str = "2026-07-28";

/// All protocol revisions served, newest first (advertised by `server/discover`).
pub const SUPPORTED_VERSIONS: &[&str] = &[VERSION_2026, "2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Handshake (`initialize`) protocol revisions served, newest first. A client asking for one of
/// these gets it; a client asking for another (or none) gets the newest handshake revision.
pub const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

pub const PROTOCOL_VERSION_META_KEY: &str = "io.modelcontextprotocol/protocolVersion";
pub const SERVER_INFO_META_KEY: &str = "io.modelcontextprotocol/serverInfo";

/// Cache TTL advertised on `server/discover` and `tools/list` (`SEP-2549`): tool definitions
/// never mutate during a process lifetime.
pub const LIST_TTL_MS: u64 = 3_600_000;

/// The revision answered to an `initialize` client asking for `asked`.
pub fn version(asked: &J) -> &'static str {
    VERSIONS.iter().find(|v| asked == **v).unwrap_or(&VERSIONS[0])
}

/// Resolve the effective protocol version for a request: per-request MCP 2.0 `_meta` takes
/// precedence over a prior `initialize` handshake. Unknown `_meta` versions return an
/// `UnsupportedProtocolVersionError` (`SEP-2575`).
pub fn request_version(params: &J, negotiated: Option<&'static str>) -> Result<Option<&'static str>, String> {
    if let Some(v) = params.get("_meta").and_then(|m| m.get(PROTOCOL_VERSION_META_KEY)).and_then(J::as_str) {
        return SUPPORTED_VERSIONS
            .iter()
            .copied()
            .find(|&s| s == v)
            .map(Some)
            .ok_or_else(|| format!("UnsupportedProtocolVersionError: unsupported protocolVersion '{v}'; supported: {}", SUPPORTED_VERSIONS.join(", ")));
    }
    Ok(negotiated)
}

pub fn server_info() -> J {
    json!({
        "name": "ink",
        "title": "Ink",
        "version": env!("CARGO_PKG_VERSION"),
        "description": "An implicit geometry kernel: exact answers about .ink models (requirements, mass, bounds, interference, renders, meshes).",
        "websiteUrl": "https://inkbuild.com",
    })
}

/// The answer to `initialize`: the revision, the capabilities (tools only; the list never
/// changes while the server runs), who serves it, and how to use it.
pub fn initialized(params: &J, instructions: String) -> J {
    json!({
        "protocolVersion": version(&params["protocolVersion"]),
        "capabilities": {"tools": {"listChanged": false}},
        "serverInfo": server_info(),
        "instructions": instructions,
    })
}

/// The answer to MCP 2.0 `server/discover` (`2026-07-28`): supported versions, capabilities
/// (tools, `ui://` resources, and the `tasks` + `ui` extensions), server identity, instructions,
/// and list cache hints.
pub fn discovered(instructions: String) -> J {
    json!({
        "resultType": "complete",
        "supportedVersions": SUPPORTED_VERSIONS,
        "capabilities": {
            "tools": {"listChanged": false},
            "resources": {"subscribe": false, "listChanged": false},
            "extensions": {
                super::tasks::TASKS_EXT_KEY: {},
                super::apps::UI_EXT_KEY: {"mimeTypes": [super::apps::MCP_APP_MIME]},
            },
        },
        "instructions": instructions,
        "ttlMs": LIST_TTL_MS,
        "cacheScope": "public",
        "_meta": {
            SERVER_INFO_META_KEY: server_info(),
        },
    })
}

pub fn answer(id: J, result: J) -> J {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

pub fn error(id: J, code: i32, message: String) -> J {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// Whether `effective_version` supports `structuredContent` and `resource_link` content blocks
/// (MCP >= `2025-06-18`, including `2025-11-25` and `2026-07-28`).
pub fn supports_modern_content(effective_version: Option<&str>) -> bool {
    matches!(effective_version, Some(VERSION_2026 | "2025-11-25" | "2025-06-18"))
}

/// A tool's answer that is an error the caller can act on (MCP's tool execution error), not a
/// protocol error.
pub fn refused(text: String, modern: bool) -> J {
    let error = json!({"ok":false,"error":{"code":"invalid_request","message":text}});
    tool_result(vec![json!({"type":"text","text":if modern {error.to_string()}else{text}})], error, false, modern)
}

/// Display text may be shortened independently. Never recover the machine answer from it.
pub fn tool_result(content: Vec<J>, answer: J, ok: bool, modern: bool) -> J {
    let mut out = json!({"content":content,"isError":!ok});
    if modern && answer.is_object() {
        out["structuredContent"] = answer;
    }
    out
}

/// MIME type for written CAD/engineering artifacts advertised via MCP `resource_link`.
pub fn artifact_mime(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "stl" => Some("model/stl"),
        "3mf" => Some("model/3mf"),
        "inkb" => Some("application/octet-stream"),
        "glb" => Some("model/gltf-binary"),
        "step" | "stp" => Some("model/step"),
        "dxf" => Some("image/vnd.dxf"),
        "svg" => Some("image/svg+xml"),
        "png" => Some("image/png"),
        "html" | "htm" => Some("text/html"),
        "json" => Some("application/json"),
        "gcode" => Some("text/x.gcode"),
        "csv" => Some("text/csv"),
        "pdf" => Some("application/pdf"),
        _ => None,
    }
}

/// Build an MCP `resource_link` content block for a written local artifact file.
pub fn resource_link(path: &Path, description: &str) -> Option<J> {
    let mime = artifact_mime(path)?;
    let abs = path.canonicalize().ok()?;
    let name = abs.file_name()?.to_string_lossy().into_owned();
    let uri = file_uri(&abs);
    Some(json!({
        "type": "resource_link",
        "uri": uri,
        "name": name,
        "description": description,
        "mimeType": mime,
    }))
}

fn file_uri(abs: &Path) -> String {
    let cleaned = crate::winpath::strip_verbatim_str(&abs.to_string_lossy());
    let raw = cleaned.replace('\\', "/");
    let mut encoded = String::with_capacity(raw.len() + 8);
    if let Some(unc) = raw.strip_prefix("//") {
        encoded.push_str("file://");
        for b in unc.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~' | b':') {
                encoded.push(b as char);
            } else {
                encoded.push_str(&format!("%{b:02X}"));
            }
        }
        return encoded;
    }
    encoded.push_str(if raw.starts_with('/') { "file://" } else { "file:///" });
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~' | b':') {
            encoded.push(b as char);
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_served_revision_is_answered_and_any_other_gets_the_newest() {
        for v in VERSIONS {
            assert_eq!(version(&json!(v)), *v);
        }
        for asked in [json!("2099-01-01"), json!(null), json!(20251125)] {
            assert_eq!(version(&asked), "2025-11-25");
        }
    }

    #[test]
    fn stateless_meta_version_and_resource_link_helpers_work() {
        let p = json!({"_meta": {PROTOCOL_VERSION_META_KEY: VERSION_2026}});
        assert_eq!(request_version(&p, None).unwrap(), Some(VERSION_2026));
        assert!(supports_modern_content(Some(VERSION_2026)));
        assert!(!supports_modern_content(Some("2025-03-26")));
        let bad = json!({"_meta": {PROTOCOL_VERSION_META_KEY: "2099-01-01"}});
        assert!(request_version(&bad, None).is_err_and(|e| e.contains("UnsupportedProtocolVersionError")));
        assert_eq!(file_uri(Path::new("/tmp/my part#1.stl")), "file:///tmp/my%20part%231.stl");
        assert_eq!(file_uri(Path::new(r"\\?\C:\Users\Will Smith\My Part.stl")), "file:///C:/Users/Will%20Smith/My%20Part.stl");
        assert_eq!(file_uri(Path::new(r"\\?\UNC\fileserver\cad share\bot.stl")), "file://fileserver/cad%20share/bot.stl");
        assert_eq!(artifact_mime(Path::new("part.inkb")), Some("application/octet-stream"));
        assert_eq!(artifact_mime(Path::new("part.3mf")), Some("model/3mf"));
        assert_eq!(artifact_mime(Path::new("part.step")), Some("model/step"));
        assert_eq!(artifact_mime(Path::new("notes.txt")), None);
    }
}
