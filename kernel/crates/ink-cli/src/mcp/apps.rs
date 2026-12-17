//! MCP Apps (`SEP-1865` / `io.modelcontextprotocol/ui`) interactive widgets (`ui://ink/...`).
//!
//! Serves self-contained `text/html;profile=mcp-app` views: the 3D/render viewer always, and a
//! table view for a plugin's command only where this `ink` has that command (`WIDGETS`), plus
//! dynamic `ui://ink/artifact/<n>` resources for the HTML reports a command writes. Terminal and
//! legacy clients ignore `_meta.ui` and fall back to the standard `content` +
//! `structuredContent` + `resource_link` blocks.

use serde_json::{Value as J, json};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const UI_EXT_KEY: &str = "io.modelcontextprotocol/ui";
pub const MCP_APP_MIME: &str = "text/html;profile=mcp-app";
pub const VIEWER_URI: &str = "ui://ink/viewer";
pub const BOM_URI: &str = "ui://ink/bom";
pub const TOPPER_URI: &str = "ui://ink/topper";

const MAX_ARTIFACTS: usize = 64;

/// A built-in widget: its URI, name, title and description, and the commands whose results it
/// shows. One with commands is offered only where this `ink` has one of them.
struct Widget {
    uri: &'static str,
    mode: &'static str,
    title: &'static str,
    description: &'static str,
    commands: &'static [&'static str],
}

const WIDGETS: &[Widget] = &[
    Widget { uri: VIEWER_URI, mode: "viewer", title: "Ink 3D & Render Viewer", description: "Interactive preview for Ink renders, meshes, and geometry outputs.", commands: &[] },
    Widget { uri: BOM_URI, mode: "bom", title: "Ink BOM & Order Parts", description: "Interactive bill of materials and supplier order breakdown.", commands: &["bom", "buy"] },
    Widget {
        uri: TOPPER_URI,
        mode: "topper",
        title: "Ink Breadboard Topper & PCB",
        description: "Interactive PCB assembly, pinout, and breadboard topper view.",
        commands: &["pcb"],
    },
];

/// Whether this `ink` answers `cmd`: a command of its own or its registry's, a built-in tool's or an external plugin's.
fn offered(cmd: &str) -> bool {
    super::ops::commands().contains(&cmd) || crate::plugin::command(cmd).is_some()
}

#[derive(Clone)]
struct HtmlArtifact {
    uri: String,
    name: String,
    description: String,
    path: PathBuf,
}

#[derive(Default)]
struct AppState {
    next_id: u64,
    artifacts: VecDeque<HtmlArtifact>,
}

/// Session-scoped registry of dynamic `ui://ink/artifact/<id>` HTML views alongside the built-in
/// `ui://ink/...` widgets this `ink` offers.
#[derive(Clone)]
pub struct AppStore {
    inner: Arc<Mutex<AppState>>,
    offered: fn(&str) -> bool,
}

impl Default for AppStore {
    fn default() -> Self {
        AppStore::new(offered)
    }
}

impl AppStore {
    /// A store whose widgets are those `offered` (whether this `ink` answers a command) allows.
    fn new(offered: fn(&str) -> bool) -> Self {
        AppStore { inner: Arc::default(), offered }
    }

    fn widgets(&self) -> impl Iterator<Item = &'static Widget> + '_ {
        WIDGETS.iter().filter(|w| w.commands.is_empty() || w.commands.iter().any(|c| (self.offered)(c)))
    }

    /// Choose and register the interactive MCP App URI for a successful `tools/call` result.
    pub fn attach_ui(&self, cmd: &str, written_paths: &[PathBuf], has_image: bool) -> Option<String> {
        if let Some(html) = written_paths.iter().find(|p| is_html(p))
            && let Some(uri) = self.register_html(html, cmd)
        {
            return Some(uri);
        }
        if let Some(w) = self.widgets().find(|w| w.commands.contains(&cmd)) {
            return Some(w.uri.to_string());
        }
        (has_image || written_paths.iter().any(|p| is_visual_artifact(p))).then(|| VIEWER_URI.to_string())
    }

    /// Register a local written `.html` file as a `ui://ink/artifact/<id>` MCP App resource.
    pub fn register_html(&self, path: &Path, cmd: &str) -> Option<String> {
        let abs = path.canonicalize().ok()?;
        if !std::fs::metadata(&abs).is_ok_and(|m| m.is_file()) {
            return None;
        }
        let name = abs.file_name()?.to_string_lossy().into_owned();
        let mut s = self.inner.lock().unwrap();
        if let Some(existing) = s.artifacts.iter().find(|a| a.path == abs) {
            return Some(existing.uri.clone());
        }
        s.next_id += 1;
        let uri = format!("ui://ink/artifact/{}", s.next_id);
        s.artifacts.push_back(HtmlArtifact { uri: uri.clone(), name, description: format!("Interactive HTML view written by ink {cmd}"), path: abs });
        while s.artifacts.len() > MAX_ARTIFACTS {
            s.artifacts.pop_front();
        }
        Some(uri)
    }

    /// List all `ui://ink/...` MCP App resources (`resources/list`).
    pub fn list(&self) -> Vec<J> {
        let mut out: Vec<J> = self.widgets().map(|w| resource_entry(w.uri, w.mode, w.title, w.description)).collect();
        let s = self.inner.lock().unwrap();
        for a in &s.artifacts {
            out.push(resource_entry(&a.uri, &a.name, &a.name, &a.description));
        }
        out
    }

    /// Read a `ui://ink/...` resource (`resources/read`) as `text/html;profile=mcp-app`.
    pub fn read(&self, uri: &str) -> Result<J, String> {
        let html = match self.widgets().find(|w| w.uri == uri) {
            Some(w) => widget_html(w.mode, w.title),
            None => {
                let path = {
                    let s = self.inner.lock().unwrap();
                    s.artifacts.iter().find(|a| a.uri == uri).map(|a| a.path.clone())
                }
                .ok_or_else(|| format!("unknown resource '{uri}'"))?;
                let raw = std::fs::read_to_string(&path).map_err(|e| format!("cannot read resource '{uri}': {e}"))?;
                with_mcp_app_bridge(&raw)
            }
        };
        Ok(json!({
            "contents": [{
                "uri": uri,
                "mimeType": MCP_APP_MIME,
                "text": html,
                "_meta": {"ui": {"prefersBorder": true}},
            }],
        }))
    }
}

fn resource_entry(uri: &str, name: &str, title: &str, description: &str) -> J {
    json!({
        "uri": uri,
        "name": name,
        "title": title,
        "description": description,
        "mimeType": MCP_APP_MIME,
    })
}

fn is_html(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "html" | "htm"))
}

fn is_visual_artifact(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "inkb" | "glb" | "stl" | "3mf" | "svg" | "png"))
}

/// Inject a minimal SEP-1865 `ui/initialize` handshake shim into an existing Ink HTML file
/// (such as a BOM packet, breadboard topper, or 3D manual) so MCP App hosts can mount it cleanly.
pub fn with_mcp_app_bridge(html: &str) -> String {
    if html.contains("ui/initialize") {
        return html.to_string();
    }
    const SHIM: &str = concat!(
        "<script>(function(){if(window.parent===window)return;",
        "var id=1;window.addEventListener('message',function(e){var m=e.data;",
        "if(m&&m.jsonrpc==='2.0'&&m.id===1&&m.result){",
        "window.parent.postMessage({jsonrpc:'2.0',method:'ui/notifications/initialized',params:{}},'*');}});",
        "window.parent.postMessage({jsonrpc:'2.0',id:id,method:'ui/initialize',params:{",
        "protocolVersion:'2026-01-26',appInfo:{name:'ink-artifact',version:'1.0.0'},appCapabilities:{}}},'*');",
        "})();</script>"
    );
    if let Some(pos) = html.rfind("</body>") {
        let mut out = String::with_capacity(html.len() + SHIM.len());
        out.push_str(&html[..pos]);
        out.push_str(SHIM);
        out.push_str(&html[pos..]);
        out
    } else {
        format!("{html}{SHIM}")
    }
}

fn widget_html(mode: &str, title: &str) -> String {
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title}</title>
<style>
:root{{color-scheme:light dark;--bg:#ffffff;--fg:#14161a;--muted:#5c6470;--card:#f5f6f8;--border:#dde1e8;--accent:#5b4bff;}}
@media (prefers-color-scheme:dark){{:root{{--bg:#111318;--fg:#eef0f4;--muted:#9aa3b2;--card:#1a1e26;--border:#2c323f;--accent:#8a7dff;}}}}
*{{box-sizing:border-box;}}
body{{margin:0;padding:14px;font:13px/1.45 -apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif;background:var(--bg);color:var(--fg);}}
header{{display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:12px;padding-bottom:8px;border-bottom:1px solid var(--border);}}
h1{{margin:0;font-size:14px;font-weight:600;}}
.badge{{font-size:11px;color:var(--muted);background:var(--card);border:1px solid var(--border);border-radius:999px;padding:2px 8px;}}
.grid{{display:grid;gap:10px;}}
.card{{background:var(--card);border:1px solid var(--border);border-radius:8px;padding:10px 12px;}}
.media img{{display:block;max-width:100%;height:auto;border-radius:6px;background:#0d0f14;}}
.links{{display:flex;flex-wrap:wrap;gap:6px;margin-top:6px;}}
.btn{{display:inline-flex;align-items:center;gap:5px;padding:5px 10px;border-radius:6px;border:1px solid var(--border);background:var(--bg);color:var(--fg);font:inherit;cursor:pointer;text-decoration:none;}}
.btn.primary{{background:var(--accent);border-color:var(--accent);color:#fff;}}
table{{width:100%;border-collapse:collapse;font-size:12px;}}
th,td{{text-align:left;padding:6px 8px;border-bottom:1px solid var(--border);vertical-align:top;}}
th{{color:var(--muted);font-weight:600;}}
pre{{margin:0;white-space:pre-wrap;word-break:break-word;font:12px/1.4 ui-monospace,SFMono-Regular,Menlo,monospace;max-height:260px;overflow:auto;}}
.empty{{color:var(--muted);padding:16px 0;text-align:center;}}
</style>
</head>
<body data-mode="{mode}">
<header><h1>{title}</h1><span class="badge" id="status">Waiting for Ink output…</span></header>
<main id="root" class="grid"><div class="empty">Run an Ink tool to inspect its interactive output here.</div></main>
<script>
(function(){{
  var MODE=document.body.dataset.mode;
  var root=document.getElementById('root');
  var status=document.getElementById('status');
  var nextId=1;
  function esc(s){{return String(s==null?'':s).replace(/[&<>"']/g,function(c){{return({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}})[c];}});}}
  function send(msg){{if(window.parent&&window.parent!==window)window.parent.postMessage(msg,'*');}}
  function req(method,params){{var id=nextId++;send({{jsonrpc:'2.0',id:id,method:method,params:params||{{}}}});return id;}}
  function openLink(url){{if(window.parent&&window.parent!==window){{req('ui/open-link',{{url:url}});}}else{{window.open(url,'_blank','noopener');}}}}
  function parseData(result){{
    if(result&&result.structuredContent&&typeof result.structuredContent==='object')return result.structuredContent;
    var items=(result&&result.content)||[];
    for(var i=0;i<items.length;i++){{
      if(items[i].type==='text'&&items[i].text){{
        try{{var j=JSON.parse(items[i].text);if(j&&typeof j==='object')return j;}}catch(_e){{}}
      }}
    }}
    return null;
  }}
  function renderResult(result){{
    status.textContent=result&&result.isError?'Error':'Ready';
    var items=(result&&result.content)||[];
    var data=parseData(result);
    var html=[];
    var images=items.filter(function(c){{return c.type==='image'&&c.data;}});
    for(var i=0;i<images.length;i++){{
      var mime=images[i].mimeType||'image/png';
      html.push('<div class="card media"><img alt="Ink render" src="data:'+esc(mime)+';base64,'+esc(images[i].data)+'"></div>');
    }}
    var links=[];
    items.forEach(function(c){{if(c.type==='resource_link'&&c.uri)links.push({{label:c.name||c.uri,url:c.uri}});}});
    if(data&&typeof data.url==='string')links.unshift({{label:'Open 3D Viewer',url:data.url,primary:true}});
    if(data&&Array.isArray(data.files))data.files.forEach(function(f){{if(f&&f.url)links.push({{label:f.name||f.url,url:f.url}});}});
    if(links.length){{
      html.push('<div class="card"><div class="links">'+links.map(function(l){{
        return '<button type="button" class="btn'+(l.primary?' primary':'')+'" data-url="'+esc(l.url)+'">'+esc(l.label)+'</button>';
      }}).join('')+'</div></div>');
    }}
    var rows=(data&&(data.items||data.parts||data.bom||data.components))||null;
    if(Array.isArray(rows)&&rows.length&&(MODE==='bom'||MODE==='topper')){{
      var cols=Object.keys(rows[0]).slice(0,6);
      html.push('<div class="card"><table><thead><tr>'+cols.map(function(k){{return '<th>'+esc(k)+'</th>';}}).join('')+'</tr></thead><tbody>'+
        rows.map(function(r){{return '<tr>'+cols.map(function(k){{var v=r[k];return '<td>'+esc(typeof v==='object'&&v!==null?JSON.stringify(v):v)+'</td>';}}).join('')+'</tr>';}}).join('')+
        '</tbody></table></div>');
    }}else if(data){{
      var keys=Object.keys(data).filter(function(k){{return typeof data[k]!=='object'||data[k]===null;}}).slice(0,12);
      if(keys.length){{
        html.push('<div class="card"><table><tbody>'+keys.map(function(k){{return '<tr><th>'+esc(k)+'</th><td>'+esc(data[k])+'</td></tr>';}}).join('')+'</tbody></table></div>');
      }}else{{
        html.push('<div class="card"><pre>'+esc(JSON.stringify(data,null,2))+'</pre></div>');
      }}
    }}else{{
      var txt=items.filter(function(c){{return c.type==='text';}}).map(function(c){{return c.text;}}).join('\n');
      if(txt)html.push('<div class="card"><pre>'+esc(txt)+'</pre></div>');
    }}
    root.innerHTML=html.join('')||'<div class="empty">No displayable output.</div>';
    root.querySelectorAll('[data-url]').forEach(function(b){{b.addEventListener('click',function(){{openLink(b.getAttribute('data-url'));}});}});
  }}
  var initId=req('ui/initialize',{{protocolVersion:'2026-01-26',appInfo:{{name:'ink-'+MODE,version:'1.0.0'}},appCapabilities:{{}}}});
  window.addEventListener('message',function(e){{
    var m=e.data;if(!m||m.jsonrpc!=='2.0')return;
    if(m.id===initId&&m.result){{
      send({{jsonrpc:'2.0',method:'ui/notifications/initialized',params:{{}}}});
      if(m.result.hostContext&&m.result.hostContext.theme==='dark')document.documentElement.style.colorScheme='dark';
      if(m.result.hostContext&&m.result.hostContext.theme==='light')document.documentElement.style.colorScheme='light';
      return;
    }}
    if(m.method==='ui/notifications/tool-result'&&m.params)renderResult(m.params);
  }});
}})();
</script>
</body>
</html>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_apps_list_and_read_with_mcp_app_mime() {
        let store = AppStore::new(|_| true);
        let list = store.list();
        assert_eq!(list.len(), 3);
        for uri in [VIEWER_URI, BOM_URI, TOPPER_URI] {
            assert!(list.iter().any(|r| r["uri"] == uri && r["mimeType"] == MCP_APP_MIME));
            let res = store.read(uri).unwrap();
            let c = &res["contents"][0];
            assert_eq!(c["uri"], uri);
            assert_eq!(c["mimeType"], MCP_APP_MIME);
            let html = c["text"].as_str().unwrap();
            assert!(html.contains("ui/initialize") && html.contains("ui/notifications/tool-result"));
        }
        assert!(store.read("ui://ink/missing").is_err());
    }

    #[test]
    fn a_widget_is_offered_only_where_one_of_its_commands_is() {
        let store = AppStore::new(|c| c == "pcb");
        let uris: Vec<J> = store.list().iter().map(|r| r["uri"].clone()).collect();
        assert_eq!(uris, [VIEWER_URI, TOPPER_URI]);
        assert!(store.read(BOM_URI).is_err());
        assert_eq!(store.attach_ui("bom", &[], false), None);
        // The kernel's own commands are none of them: only a plugin or built-in tool brings one.
        assert!(WIDGETS.iter().flat_map(|w| w.commands).all(|c| !super::super::ops::commands().contains(c)));
    }

    #[test]
    fn dynamic_html_artifact_registers_deduplicates_and_injects_bridge() {
        let dir = std::env::temp_dir().join(format!("ink-apps-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let html_path = dir.join("order-packet.html");
        std::fs::write(&html_path, "<!doctype html><html><body><h1>Order Parts</h1></body></html>").unwrap();

        let store = AppStore::new(|_| true);
        let u1 = store.attach_ui("buy", std::slice::from_ref(&html_path), false).unwrap();
        let u2 = store.attach_ui("buy", std::slice::from_ref(&html_path), false).unwrap();
        assert_eq!(u1, u2);
        assert!(u1.starts_with("ui://ink/artifact/"));
        assert_eq!(store.list().len(), 4);

        let read = store.read(&u1).unwrap();
        assert_eq!(read["contents"][0]["mimeType"], MCP_APP_MIME);
        let text = read["contents"][0]["text"].as_str().unwrap();
        assert!(text.contains("<h1>Order Parts</h1>") && text.contains("ui/initialize"));

        assert_eq!(store.attach_ui("pcb", &[], false).as_deref(), Some(TOPPER_URI));
        assert_eq!(store.attach_ui("bom", &[], false).as_deref(), Some(BOM_URI));
        assert_eq!(store.attach_ui("render", &[], true).as_deref(), Some(VIEWER_URI));
        assert_eq!(store.attach_ui("check", &[], false), None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
