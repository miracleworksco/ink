//! The HTML dashboard: verdict, check cards, findings table and overlay.

use super::overlay::render_svg_overlay;
use super::{escape_html, num, opt_mm, v3};
use crate::interfere;
use crate::manifest::VerifyReport;
use crate::scene::AssemblyScene;
use crate::types::{CheckVerdict, WallOutcome, WallThicknessResult};
use serde_json::Value;
use std::fmt::Write as _;

#[derive(Clone, Copy)]
enum Status {
    Passed,
    Failed,
    Incomplete,
    Measured,
    Nothing,
    NotRun,
}

impl Status {
    fn of(verdict: CheckVerdict) -> Self {
        match verdict {
            CheckVerdict::Passed => Self::Passed,
            CheckVerdict::Failed => Self::Failed,
            CheckVerdict::Incomplete => Self::Incomplete,
            CheckVerdict::NothingToCheck => Self::Nothing,
        }
    }
    fn pill(self, size: &str) -> String {
        let (look, says) = match self {
            Self::Passed => ("pass", "PASSED"),
            Self::Failed => ("fail", "FAILED"),
            Self::Incomplete => ("warn", "INCOMPLETE"),
            Self::Measured => ("info", "MEASURED"),
            Self::Nothing => ("off", "NOTHING TO CHECK"),
            Self::NotRun => ("off", "NOT RUN"),
        };
        format!(r#"<span class="pill{size} {look}">{says}</span>"#)
    }
}

fn card(o: &mut String, title: &str, status: Status, metrics: &[(&str, String)]) {
    let _ = write!(o, r#"<section class="card"><header><h3>{}</h3>{}</header>"#, escape_html(title), status.pill(""));
    if metrics.is_empty() {
        o.push_str("<p>Not requested in this run.</p></section>");
        return;
    }
    o.push_str("<dl>");
    for (k, v) in metrics {
        let _ = write!(o, "<dt>{}</dt><dd>{}</dd>", escape_html(k), escape_html(v));
    }
    o.push_str("</dl></section>");
}

struct Row {
    kind: &'static str,
    failing: bool,
    subject: String,
    measure: String,
    location: String,
    detail: String,
    /// Pre-rendered trusted HTML (e.g. DFM pills) appended after the escaped detail.
    extra_html: String,
}

fn dfm_pills(w: &WallThicknessResult) -> String {
    w.dfm_flags
        .iter()
        .map(|f| {
            let name = serde_json::to_value(f).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
            let cls = if name == "passed_all_dfm" { "pass" } else { "warn" };
            format!(r#"<span class="pill sm {cls}">{}</span>"#, escape_html(&name.replace('_', " ")))
        })
        .collect()
}

fn finding_rows(report: &VerifyReport) -> Vec<Row> {
    let mut rows = Vec::new();
    for f in report.interfere.iter().flat_map(interfere::findings) {
        rows.push(Row { kind: f.kind, failing: true, subject: f.subject(), measure: f.measure, location: v3(f.at.map(|[p, _]| p)), detail: f.detail, extra_html: String::new() });
    }
    if let Some(sq) = &report.sequence_result {
        for st in sq.per_step.iter().filter(|s| !s.swept.passed) {
            let sw = &st.swept;
            rows.push(Row {
                kind: "blocked",
                failing: true,
                subject: format!("step {}{}: {}", st.step, st.step_id.as_deref().map(|i| format!(" ({i})")).unwrap_or_default(), sw.moving.join(", ")),
                measure: opt_mm(sw.min_gap_mm),
                location: v3(sw.witness_point),
                detail: format!(
                    "blocked by {} at {} of {} mm travel (certified {} mm) · {} · {}",
                    sw.blocked_by.as_deref().unwrap_or("?"),
                    sw.failure_t_mm.map_or_else(|| "—".into(), |t| format!("{t:.4} mm")),
                    num(sw.total_travel_mm, 3),
                    num(sw.certified_travel_mm, 4),
                    sw.status,
                    sw.reason
                ),
                extra_html: String::new(),
            });
        }
        for st in &sq.per_step {
            for t in st.tool_checks.iter().filter(|t| !t.passed) {
                rows.push(Row {
                    kind: "tool access",
                    failing: true,
                    subject: format!("step {}: {}", st.step, t.target_part),
                    measure: opt_mm(t.min_clearance_mm),
                    location: v3(t.witness_point),
                    detail: t.reason.clone(),
                    extra_html: String::new(),
                });
            }
        }
    }
    for w in &report.wall_results {
        let failing = matches!(w.outcome(), WallOutcome::Failed | WallOutcome::Incomplete);
        rows.push(Row {
            kind: match w.outcome() {
                WallOutcome::Failed => "thin wall",
                WallOutcome::Incomplete => "unmeasured wall",
                _ => "wall",
            },
            failing,
            subject: w.part.clone(),
            measure: if w.thinnest_measured_mm.is_finite() { format!("{:.4} mm", w.thinnest_measured_mm) } else { "—".into() },
            location: v3(w.worst_point_a),
            detail: format!(
                "min {} · p01 {} · p05 {} · median {} · {} / {} rays valid · {} violations ({:.2}% area)",
                w.min_wall_mm.map_or_else(|| "—".into(), |m| format!("{m:.3}")),
                num(w.p01_mm, 3),
                num(w.p05_mm, 3),
                num(w.median_mm, 3),
                w.n_valid_hits,
                w.n_rays,
                w.n_violations,
                100.0 * w.violation_area_frac
            ),
            extra_html: dfm_pills(w),
        });
    }
    rows
}

/// What `ink interfere` was asked, and how many of each kind it did not pass.
fn asked(answer: &Value) -> Vec<(&'static str, String)> {
    let count = |of: &Value, key: &str| of[key].as_u64().unwrap_or(0).to_string();
    let (scope, gap) = (&answer["verification_scope"], &answer["min_clearance"]);
    let mut said = vec![("overlapping pairs", count(answer, "overlapping_pairs"))];
    if gap.is_object() {
        said.push(("too close", format!("{} under {} mm", count(gap, "too_close"), gap["required"])));
    }
    if let Some(volumes) = answer["keepouts"].as_array() {
        said.push(("keep-outs entered", volumes.iter().filter(|k| k["status"] == "fails").count().to_string()));
    }
    said.push(("not settled", count(answer, "undecided_pairs")));
    said.push(("flat faces pass up to", format!("{} mm", answer["overlap_passed"])));
    let span = &scope["t_span"];
    said.push(if span.is_array() { ("over", format!("{} to {} s", span[0], span[1])) } else { ("at", format!("t = {} s", scope["at_time"])) });
    if scope["outside_contact_zones"] == false {
        said.push(("contact zones", "not excused".into()));
    }
    said.push(("time", format!("{} ms", answer["ms"])));
    said
}

const CSS: &str = r#"
:root{--bg:#f4f6f9;--panel:#ffffff;--ink:#111a26;--muted:#5b6b80;--line:#dde3ea;--pass:#0f8a4a;--pass-bg:#dcf5e7;--fail:#c81e3f;--fail-bg:#fde2e7;--warn:#a86200;--warn-bg:#fff0d6;--info:#1d5fa8;--info-bg:#e0edfb;--off:#6b7785;--off-bg:#eceff3;--accent:#1d5fa8}
@media (prefers-color-scheme:dark){:root:not([data-theme="light"]){--bg:#0a1220;--panel:#111c2e;--ink:#e3ecf7;--muted:#8ea3bd;--line:#203250;--pass:#4ade80;--pass-bg:#0f2e1f;--fail:#ff6b85;--fail-bg:#3a1420;--warn:#ffb020;--warn-bg:#3a2a0c;--info:#7ab8ff;--info-bg:#132c4a;--off:#8a96a6;--off-bg:#1b2638;--accent:#7ab8ff}}
:root[data-theme="dark"]{--bg:#0a1220;--panel:#111c2e;--ink:#e3ecf7;--muted:#8ea3bd;--line:#203250;--pass:#4ade80;--pass-bg:#0f2e1f;--fail:#ff6b85;--fail-bg:#3a1420;--warn:#ffb020;--warn-bg:#3a2a0c;--info:#7ab8ff;--info-bg:#132c4a;--off:#8a96a6;--off-bg:#1b2638;--accent:#7ab8ff}
*{box-sizing:border-box}html,body{margin:0}
body{background:var(--bg);color:var(--ink);font:14px/1.5 system-ui,-apple-system,"Segoe UI",Roboto,sans-serif}
main{max-width:1120px;margin:0 auto;padding:24px 16px 48px}
.mono,td.num,td.loc,dd{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace}
.banner{display:flex;flex-wrap:wrap;align-items:center;gap:12px 20px;background:var(--panel);border:1px solid var(--line);border-radius:12px;padding:18px 20px}
.banner h1{margin:0;font-size:20px;letter-spacing:-.01em;word-break:break-all}
.banner .meta{display:flex;flex-wrap:wrap;gap:6px 18px;color:var(--muted);font-size:13px;width:100%}
.banner .meta b{color:var(--ink);font-weight:600}
.pill{display:inline-block;border-radius:999px;padding:2px 10px;font:700 12px/1.6 ui-monospace,Menlo,monospace;letter-spacing:.06em}
.pill.big{font-size:15px;padding:4px 16px}.pill.sm{font-size:10px;padding:0 7px;margin:2px 4px 0 0}
.pass{color:var(--pass);background:var(--pass-bg)}.fail{color:var(--fail);background:var(--fail-bg)}
.warn{color:var(--warn);background:var(--warn-bg)}.info{color:var(--info);background:var(--info-bg)}.off{color:var(--off);background:var(--off-bg)}
.cards{display:grid;grid-template-columns:repeat(auto-fit,minmax(240px,1fr));gap:12px;margin:16px 0;align-items:start}
.card p{margin:0;font-size:12.5px;color:var(--muted)}
.card{background:var(--panel);border:1px solid var(--line);border-radius:12px;padding:14px 16px}
.card header{display:flex;justify-content:space-between;align-items:center;margin-bottom:8px}
.card h3{margin:0;font-size:14px}
.card dl{display:grid;grid-template-columns:auto 1fr;gap:3px 12px;margin:0;font-size:12.5px}
.card dt{color:var(--muted)}.card dd{margin:0;text-align:right;overflow-wrap:anywhere}
h2{font-size:15px;margin:28px 0 10px;letter-spacing:.01em}
.panel{background:var(--panel);border:1px solid var(--line);border-radius:12px;padding:14px;overflow:hidden}
.drawing svg{display:block;width:100%;height:auto;max-width:776px;margin:0 auto;border-radius:8px}
.layers{display:flex;flex-wrap:wrap;gap:6px 14px;font-size:12.5px;color:var(--muted);margin:0 0 10px}
.layers label{cursor:pointer;user-select:none}
.filters{display:flex;gap:6px;margin:0 0 10px}
.filters button{font:inherit;font-size:12.5px;border:1px solid var(--line);background:var(--panel);color:var(--muted);border-radius:999px;padding:3px 12px;cursor:pointer}
.filters button[aria-pressed="true"]{color:var(--ink);border-color:var(--accent)}
.tablewrap{overflow-x:auto}
table{width:100%;border-collapse:collapse;font-size:12.5px}
th{text-align:left;color:var(--muted);font-weight:600;border-bottom:1px solid var(--line);padding:6px 8px;white-space:nowrap}
td{border-bottom:1px solid var(--line);padding:6px 8px;vertical-align:top}
td.num{white-space:nowrap;text-align:right}td.loc{white-space:nowrap;color:var(--muted)}
td.detail{color:var(--muted);min-width:240px}
.k{display:inline-block;border-radius:6px;padding:0 7px;font:700 10.5px/1.8 ui-monospace,Menlo,monospace;text-transform:uppercase;white-space:nowrap}
.k.overlap,.k.too-close,.k.blocked,.k.keep-out,.k.thin-wall{color:var(--fail);background:var(--fail-bg)}
.k.unknown{color:var(--warn);background:var(--warn-bg)}
.k.wall{color:var(--info);background:var(--info-bg)}
.muted{color:var(--muted)}
ol.problems{margin:0;padding-left:22px;font-family:ui-monospace,Menlo,monospace;font-size:12px}
details{margin-top:14px}summary{cursor:pointer;color:var(--muted)}
pre{background:var(--bg);border:1px solid var(--line);border-radius:8px;padding:10px;overflow:auto;max-height:420px;font-size:11.5px}
footer{color:var(--muted);font-size:12px;margin-top:28px}
"#;

const JS: &str = r#"
document.querySelectorAll('.layers input').forEach(function(cb){cb.addEventListener('change',function(){
  document.querySelectorAll('.iv-overlay g.'+cb.value).forEach(function(g){g.style.display=cb.checked?'':'none';});});});
document.querySelectorAll('.filters button').forEach(function(b){b.addEventListener('click',function(){
  document.querySelectorAll('.filters button').forEach(function(x){x.setAttribute('aria-pressed',x===b?'true':'false');});
  var only=b.dataset.only==='fail';
  document.querySelectorAll('#findings tbody tr').forEach(function(tr){tr.style.display=(!only||tr.dataset.fail==='1')?'':'none';});});});
"#;

/// Render a self-contained HTML+SVG visual verification report.
pub fn render_html_report(scene: &AssemblyScene, report: &VerifyReport) -> String {
    let mut o = String::with_capacity(128 * 1024);
    let n_parts = scene.parts.len();
    let n_shapes = scene.shapes.len();
    let dedup = if n_shapes > 0 { n_parts as f64 / n_shapes as f64 } else { 1.0 };
    let short = report.assembly.rsplit(['/', '\\']).next().unwrap_or(&report.assembly);
    let verdict = Status::of(report.verdict).pill(" big");

    let _ = write!(
        o,
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>ink-verify · {}</title><style>{CSS}</style></head><body><main>"#,
        escape_html(short)
    );
    let _ = write!(
        o,
        r#"<div class="banner">{verdict}<h1>{}</h1><div class="meta"><span>Parts <b>{n_parts}</b></span><span>Unique shapes <b>{n_shapes}</b></span><span>Dedup <b>{dedup:.2}×</b></span><span>Problems <b>{}</b></span><span>Total time <b>{:.1} ms</b></span><span class="mono">{}</span></div></div>"#,
        escape_html(short),
        report.problems.len(),
        report.total_wall_ms,
        escape_html(&report.assembly)
    );

    // Gate summary cards.
    o.push_str(r#"<div class="cards">"#);
    match &report.interfere {
        Some(answer) => {
            let verdict = match answer["verdict"].as_str() {
                Some("passed") => Status::Passed,
                Some("incomplete") => Status::Incomplete,
                _ => Status::Failed,
            };
            card(&mut o, "Clashes", verdict, &asked(answer));
        }
        None => card(&mut o, "Clashes", Status::NotRun, &[]),
    }
    match &report.sequence_result {
        Some(sq) => {
            let ok = sq.per_step.iter().filter(|s| s.passed()).count();
            card(
                &mut o,
                "Build Sequence",
                Status::of(sq.passed.into()),
                &[
                    ("steps proven", format!("{ok} / {}", sq.per_step.len())),
                    ("first blocked", sq.first_blocked_step.map_or_else(|| "—".into(), |s| s.to_string())),
                    ("blocked by", sq.blocked_by.clone().unwrap_or_else(|| "—".into())),
                    ("min gap", opt_mm(sq.min_gap_mm)),
                    ("status", sq.status.clone()),
                    ("time", format!("{:.1} ms", sq.wall_ms)),
                ],
            );
        }
        None => card(&mut o, "Build Sequence", Status::NotRun, &[]),
    }
    if report.wall_results.is_empty() {
        card(&mut o, "Wall X-Ray", Status::NotRun, &[]);
    } else {
        let (thin, unjudged) = report.wall_gate_counts();
        let status = if thin > 0 || report.wall_results.iter().any(|w| w.outcome() == WallOutcome::Incomplete) {
            Status::Failed
        } else if unjudged > 0 {
            Status::Measured
        } else {
            Status::Passed
        };
        let thinnest = report.wall_results.iter().min_by(|a, b| a.thinnest_measured_mm.total_cmp(&b.thinnest_measured_mm));
        let rays: usize = report.wall_results.iter().map(|w| w.n_rays).sum();
        let ms: f64 = report.wall_results.iter().map(|w| w.wall_ms).sum();
        card(
            &mut o,
            "Wall X-Ray",
            status,
            &[
                ("parts", format!("{} ({thin} thin, {unjudged} unjudged)", report.wall_results.len())),
                ("thinnest", thinnest.map_or_else(|| "—".into(), |w| format!("{} mm · {}", num(w.thinnest_measured_mm, 4), w.part))),
                ("rays", rays.to_string()),
                ("time", format!("{ms:.1} ms")),
            ],
        );
    }
    o.push_str("</div>");

    if let Some(sq) = &report.sequence_result
        && !sq.scope_notes.is_empty()
    {
        o.push_str("<h2>Sequence scope</h2><ul>");
        for note in &sq.scope_notes {
            let _ = write!(o, "<li>{}</li>", escape_html(note));
        }
        o.push_str("</ul>");
    }

    // Drawing.
    o.push_str(r#"<h2>Three-view drawing</h2><div class="panel drawing"><div class="layers">"#);
    for (cls, label) in [("parts", "part envelopes"), ("clash", "clashes"), ("near", "too close, or not settled"), ("wall", "thin walls")] {
        let _ = write!(o, r#"<label><input type="checkbox" value="{cls}" checked> {label}</label>"#);
    }
    o.push_str("</div>");
    o.push_str(&render_svg_overlay(scene, report.interfere.as_ref(), &report.wall_results));
    o.push_str("</div>");

    // Findings table.
    let rows = finding_rows(report);
    let n_fail = rows.iter().filter(|r| r.failing).count();
    let _ = write!(
        o,
        r#"<h2>Problems &amp; findings</h2><div class="panel"><div class="filters"><button data-only="all" aria-pressed="{}">All ({})</button><button data-only="fail" aria-pressed="{}">Failures ({n_fail})</button></div>"#,
        n_fail == 0,
        rows.len(),
        n_fail > 0
    );
    if rows.is_empty() {
        o.push_str(r#"<p class="muted">No gate produced findings.</p>"#);
    } else {
        o.push_str(
            r#"<div class="tablewrap"><table id="findings"><thead><tr><th>Kind</th><th>Subject</th><th>Measure</th><th>Location (mm)</th><th>Detail</th></tr></thead><tbody>"#,
        );
        for r in &rows {
            let hide = if n_fail > 0 && !r.failing { r#" style="display:none""# } else { "" };
            let kind_cls = r.kind.replace(' ', "-");
            let _ = write!(
                o,
                r#"<tr data-fail="{}"{hide}><td><span class="k {kind_cls}">{}</span></td><td>{}</td><td class="num">{}</td><td class="loc">{}</td><td class="detail">{}{}</td></tr>"#,
                u8::from(r.failing),
                escape_html(r.kind),
                escape_html(&r.subject),
                escape_html(&r.measure),
                escape_html(&r.location),
                escape_html(&r.detail),
                if r.extra_html.is_empty() { String::new() } else { format!("<div>{}</div>", r.extra_html) }
            );
        }
        o.push_str("</tbody></table></div>");
    }
    if !report.problems.is_empty() {
        let _ = write!(o, r#"<details{}><summary>All {} problems</summary><ol class="problems">"#, if report.problems.len() <= 12 { " open" } else { "" }, report.problems.len());
        for p in &report.problems {
            let _ = write!(o, "<li>{}</li>", escape_html(p));
        }
        o.push_str("</ol></details>");
    }
    let json = serde_json::to_string_pretty(report).unwrap_or_default();
    let _ = write!(o, "<details><summary>Raw JSON report</summary><pre>{}</pre></details></div>", escape_html(&json));

    let _ = write!(o, r#"<footer>Generated by ink-verify {} · exact analytic SDF, no tessellation.</footer></main><script>{JS}</script></body></html>"#, env!("CARGO_PKG_VERSION"));
    o
}
