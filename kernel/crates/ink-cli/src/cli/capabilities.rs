//! The installed command surface, independent of human help formatting.
use crate::mcp::registry;
use serde_json::{Value as J, json};

pub fn run(args: &[String]) -> i32 {
    if !args.is_empty() && args != ["--json"] {
        crate::out(&topic("capabilities").unwrap());
        return i32::from(args != ["--help"] && args != ["-h"]);
    }
    let mut commands: Vec<_> = crate::plugin::own()
        .into_iter()
        .chain(crate::plugin::external().map(|(_, c)| c.name.as_str()))
        .filter(|n| !n.starts_with('-') && crate::mcp::tools::offered(n))
        .chain(["capabilities"])
        .collect();
    commands.sort_unstable();
    commands.dedup();
    let mut operations: Vec<J> = registry::all().iter().map(|op| op.describe()).collect();
    operations.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    let mut manifest = json!({"ok":true,"schema_version":1,"binary_version":crate::version(),"mcp_profiles":["default","full","minimal"],"commands":commands,"operations":operations,
            "old_names":registry::old_names().map(|(id, now)| (id.to_owned(), json!(now))).collect::<serde_json::Map<_, _>>()});
    manifest["manifest_digest"] = json!(digest(manifest.to_string().as_bytes()));
    crate::out(&format!("{manifest}\n"));
    0
}

const TASKS: &[(&str, &str)] = &[
    (
        "body-root",
        r#"Start with (import "std") and (body plate (shape (box 40 20 3))). Use mm or explicit units. Place it with (assembly root (instance base plate)). Compare local bodies with placed paths.
ink spec --section Tour
ink inspect model.ink --targets plate,root --bounds
ink describe model.ink"#,
    ),
    (
        "tap-seat",
        r#"Put a tap frame on the plate and a seat on the bolt. Mate them face to face with (instance bolt screw (frame-of base tap) seat). For a threaded stack, (at (along-thread 4 .5) (frame-of base tap)) advances 4 mm at 0.5 mm pitch while preserving phase. Check the actual axes and engagement.
ink inspect model.ink --targets root/base,root/pin --frames --world"#,
    ),
    (
        "driven-frame",
        r#"Declare (t-span 0 2s). Turn the rotor with (instance rotor wheel (at (move 40 0 0)) (turn z (* t 90deg/s))) and attach driven parts to (frame-of rotor output). Check phase at more than one pose.
ink inspect model.ink --targets root/rotor --world --pose 1"#,
    ),
    (
        "belt-drive",
        r#"A timing belt is one (drive ...) in an assembly, after the wheels it runs round: never a slab or a ring drawn to look like one. List its stations in the belt's order, each an instance placed above, and it makes the belt's body, turns the free wheels, couples each run at its tension and claims that it closes and meshes.
(drive belt (timing-belt gt2-2mm 6) (pulley motor-pulley 20) (pulley driven 60) (idler tensioner 8) (teeth 140) (tension installed-tension 0.95) (attr density 1.31g/cm3))
Define installed-tension from the belt and drive requirements. Check the combined pull of both runs against the motor's radial load limit at the pulley's position on the shaft.
A carriage on the belt is (clamp carriage (vec x y z)); an open belt runs clamp to clamp with (length MM). Place what rides a wheel below the drive. The whole form is in the reference's section Drives (spec --section Drives); require runs its claims."#,
    ),
    (
        "chain-drive",
        r#"A roller chain is one (drive ...) too, on sprockets that have their teeth (a catalog sprocket, or std's roller-sprocket-2d): never a ring or a tube. It draws every link, turns the free sprockets, couples each run and claims that the loop closes on whole links, meshes and wraps each power sprocket 120 degrees.
(def c (roller-chain-center-distance ANSI-25 16 32 48)) ; the centres that close 48 links: place the driven sprocket c away
(drive chain (chain ANSI-25) (sprocket motor-sprocket 16) (sprocket driven 32) (links 48) (tension 0N 0.98))
Links are a whole even number. A sprocket that only tensions or guides is (sprocket PATH TEETH idler), or (sprocket PATH TEETH back) on the chain's back. (connecting-link PART) places the link that closes the loop. Standards: ANSI-25 ANSI-35 ANSI-40 ANSI-50 ANSI-60 ISO-04B ISO-05B ISO-06B ISO-08B ISO-10B. spec --section "A roller chain"."#,
    ),
    (
        "cable-drive",
        r#"A cable, wire rope or tendon is one (drive ...) from wheel to wheel in space: each wheel turns about its own frame's z, in any plane. It sweeps the cable along its tangents and wraps, turns the sheaves, couples each run as a line that only pulls, and claims that the cable keeps its length over the motion (so a joint written to move further than its drum winds fails), that no wheel bends it tighter than its rope allows (D/d) and that it meets each wheel within the fleet angle.
(drive tendon (cable 0.6 wire-rope-7x19) (anchor drum (vec 0 9 0)) (capstan drum 9) (sheave idler -8) (anchor link tip) (tension 20N 0.97) (attr density 7.85g/cm3))
RADIUS is the groove's tread radius: above 0 the cable wraps counter-clockwise about the wheel's z, below 0 clockwise. An (anchor ...) beside a wheel of the same part ends the cable on that wheel (a drum, a joint's pulley). No anchors: a loop. Two tendons pulling one joint against each other are two drives. Ropes: wire-rope-7x19 wire-rope-7x7 wire-rope-7x49 braided-rope, or (data name "..." min-sheave-ratio N max-fleet-angle DEG). spec --section "A cable or tendon"."#,
    ),
    (
        "proof",
        r#"Edit checks one pose with a default 2000 ms budget. Proof checks declared motion and requirements. It fails a part, or a separate solid of one, that nothing comes within 1 mm of and no joint or (relate ...) holds. A (contact ...) zone holds nothing. Read applied_scope, verdict and blockers. An undeclared time range needs a t-span. A passing check never grants release. Proof exits 0 for passed, 3 for failed or incomplete, 1 for an error. Edit exits 0 where it could answer. With --require-proven an estimate is no yes. In MCP set require_proven to true. A 12 mm USB gauge must fail in a narrower opening.
ink check model.ink --stage edit
ink check model.ink --stage proof --require-proven
ink interfere usb.ink --require-proven"#,
    ),
    (
        "solve-setup",
        r#"Read the study grid, load and support regions before solving. Confirm the selected study and units.
ink solve load.ink --study press --setup"#,
    ),
    (
        "cnc",
        r#"Requires the verify plugin, available at https://inkbuild.com.
Specify the actual cutter directions. Two opposed setups differ from six-face access.
ink verify dfm plate.ink --process cnc --setups 2-side --json"#,
    ),
    (
        "brake",
        r#"Check native sheet bends without --load or --name. Inspect press_brake.parts for the bend order and tooling issues. An empty plan proves nothing.
ink check sheet.ink --brake-profile standard"#,
    ),
    (
        "staged-access",
        r#"Requires the verify plugin, available at https://inkbuild.com.
List the obstructions installed at this step. Pin the handle clock and required direction. Passing clockwise alone does not establish reverse access or a positive safety margin.
ink verify tool-access access.ink --part bolt --tool hex:3 --installed wall --clock 0 --swing cw --json"#,
    ),
    (
        "handoff",
        r#"With the matching plugins installed, check drawing dimensions, STEP certification and BOM quantities separately. A placement count cannot establish pricing or availability.
ink drawing plate.ink --out drawings
ink step export plate.ink plate.step
ink bom inspect model.ink --json"#,
    ),
];

pub fn topic(name: &str) -> Option<String> {
    if let Some((_, task)) = TASKS.iter().find(|(key, _)| *key == name) {
        return Some(format!("{task}\n"));
    }
    if let Some(section) = name.strip_prefix("std.") {
        return super::std_find(section, true).or_else(|| super::std_find(section, false));
    }
    let text = match name {
        "capabilities" => "ink capabilities --json lists installed commands, operation schemas, examples and effects.",
        "syntax" => {
            let mut guide = String::from(
                "Read a task with ink help TOPIC or a library entry with ink help std.box-bounds. Mirror with (mirror-x), offset a frame with (frame-of PATH NAME STEP...), and split parallel belt loads with (share WEIGHT).\n",
            );
            for (key, task) in TASKS {
                guide += &format!("\n## {key}\n{task}\n");
            }
            return Some(guide);
        }
        "viewer" => {
            "When available, use viewer_state, viewer_open and viewer_camera to show the design. Use viewer_inspect to check one pose and viewer_playback for motion. Reserve viewer_snapshot for individual checks."
        }
        "verification" => {
            "ink check model.ink --stage proof answers overlaps over the motion, loose parts, requirements and, with verify installed, screws, and not_checked names each question left. While drafting, ink check model.ink --stage edit looks at one pose, and ink interfere model.ink --min-clearance 0.5 asks how close parts come. An undecided pair is unproved."
        }
        // Old names. A chain is a (drive ...), and one maker's bearing block is in the catalog with its own frames.
        "chain" => return topic("chain-drive"),
        "elevator" => "An elevator's bearing blocks, rollers and belts are catalog parts: ink parts elevator bearing block. Each record says how its frames sit, and ink help belt-drive or chain-drive how to drive it.",
        "wiring" => {
            "A part says where its pins are and what they do: (port out FRAME (pins + -) (pitch 5mm) (gives (+ -) 24V 4A)). An assembly says what is wired to what: (wiring loom (wire plus psu/out/+ board/in/+ (fep-wire 20 \"red\") tie-1 tie-2)). Ink hangs the wires by weight and stiffness round every part, puts on the plugs and ties, and lists them in ink bom. Pins of two rows pair by name; else say (cores (CORE FROM TO) ...). ink inspect model.ink --ports shows every pin and what is wired to it.
ink require model.ink --plain says what is wrong with the circuit: a load with no power, a swapped wire, one too thin for its fuse.
ink spec --section Wiring begins with a supply, a switch, a lamp and a fan, whole. ink spec --section Ports says what a part can say of its pins.
One cable by itself goes by a cable of its own. Give each end a port: (port-at frame lead), +z out and +x across its pins.
Held to a route: (wire-bundle a b obstacles pitch radius gap bend colors [bias] [(length MM)]), or a flat (ribbon-cable a b obstacles width thickness gap bend color [bias] [(length MM)] [(folded RADIUS)]). A ribbon twists to meet the far row. With (folded 1mm) it creases at 45 degrees instead. Both follow a port that moves with t, but a folded ribbon.
Loose, coming to rest by weight and stiffness: (settle-wires (vec (loose-wire a b (fep-wire 24) (length 130)) ...) obstacles).
Clamped on its way: say each clamp among a wire's options where the wire meets it, (spare 4) (tie-mount FRAME) (spare 4), and every wire gets a place in it. In an assembly (harness NAME CABLE) makes each wire, mount and tie a part.
Either is a cable: (cable-shape run) is its body, (cut-lengths run) its cut list. Pass inf for open space, and (min obstacles (cable-shape run)) to route the next one round it. (length 150) cuts to a bought cable's length, pin centre to pin centre. One too short is refused with the shortest that works. STEP export of twisted or folded ribbons needs --freeform.
ink spec --section \"Routed wiring\", ink spec --section \"Loose wires\", ink spec --section \"Holds\""
        }
        "print" => {
            "ink print fit FILE checks that a part fits the bed, ink print nest FILE lays several out on plates, ink print slice FILE --machine PRESET --gcode OUT writes verified G-code, and ink print submit FILE --printer ID slices it and queues it there. ink print discover, printers, queue, status and events look at printers and jobs. Over MCP each is an operation, print.fit and so on. Options: ink print --help. Guide: ink spec --section Slicer."
        }
        "pdf" | "png" | "drawings" if registry::find("drawing").is_some() => {
            "For a dimensioned PDF and PNG of the same sheet, ask ink_help for topic drawing. Its ink_write example sets dpi and projection. Use ink_render for a model preview."
        }
        "export" => {
            "Keep target, pose and overrides fixed. `ink mesh fit.ink --target spacer --param bore=8 --t 1 --print-check --out spacer.3mf` writes the file and looks over its own triangles. Inspect warnings, objects and dimensions. Whether the part can be made is ink verify dfm, asked first. See ink help mesh (STL, 3MF or GLB), ink help slice (DXF), ink help print (native SDF slicer), and step.export (add --freeform for twisted or folded ribbons, or non-elementary surfaces). For dimensioned PDF and PNG sheets see ink help drawing or ask ink_help for topic drawing."
        }
        "operations" => {
            return Some(
                json!({"topics":(["syntax","wiring","print","viewer","verification","export"].into_iter().chain(TASKS.iter().map(|t| t.0)).collect::<Vec<_>>()),"operations":registry::all().iter().map(|o|&o.id).collect::<Vec<_>>()}).to_string(),
            );
        }
        _ => return registry::find(name.strip_prefix("operation.")?).map(|op| op.describe().to_string()),
    };
    Some(format!("{text}\n"))
}

// FIPS 180-4 SHA-256 of the compact manifest before the digest field is appended.
fn digest(bytes: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut state = [0x6a09e667u32, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut data = bytes.to_vec();
    data.push(0x80);
    data.resize((data.len() + 8).next_multiple_of(64) - 8, 0);
    data.extend_from_slice(&(bytes.len() as u64 * 8).to_be_bytes());
    let sum = |words: &[u32]| words.iter().copied().fold(0, u32::wrapping_add);
    for block in data.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (dst, src) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *dst = u32::from_be_bytes(*src);
        }
        for i in 16..64 {
            let (x, y) = (w[i - 15], w[i - 2]);
            w[i] = sum(&[w[i - 16], x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3), w[i - 7], y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10)]);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for i in 0..64 {
            let t = sum(&[h, e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25), (e & f) ^ (!e & g), K[i], w[i]]);
            let u = sum(&[a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22), (a & b) ^ (a & c) ^ (b & c)]);
            [a, b, c, d, e, f, g, h] = [t.wrapping_add(u), a, b, c, d.wrapping_add(t), e, f, g];
        }
        for (s, v) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *s = s.wrapping_add(v);
        }
    }
    state.iter().map(|n| format!("{n:08x}")).collect()
}

#[test]
fn sha256_vectors() {
    assert_eq!(digest(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_eq!(digest(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"), "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");
}
