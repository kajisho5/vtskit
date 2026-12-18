//! The machine-readable contract (`vtskit contract --json`), the same
//! document as the Python package's `python -m vtskit contract --json`
//! (vtskit/contract.py).

use crate::json::Json;

fn s(x: &str) -> Json {
    Json::Str(x.to_string())
}

fn obj(items: Vec<(&str, Json)>) -> Json {
    Json::Obj(items.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn tool(id: &str, python: &str, description: &str) -> Json {
    obj(vec![("tool_id", s(id)), ("kind", s("python")), ("python", s(python)), ("writes_media", Json::Bool(id != "vtskit/plan")),
             ("mutates_input", Json::Bool(false)), ("description", s(description))])
}

pub fn contract() -> Json {
    let provides = |id: &str, tool: &str| obj(vec![("id", s(id)), ("lifecycle", s("EXPERIMENTAL")), ("tool_id", s(tool))]);
    obj(vec![
        ("skill_id", s("vtskit")),
        ("id", s("vtskit")),
        ("version", s(env!("CARGO_PKG_VERSION"))),
        ("contract_version", s("1.0")),
        ("provides", Json::Arr(vec![
            provides("dvd.titleset", "vtskit/titleset"),
            provides("dvd.video_manager", "vtskit/vmg"),
            provides("dvd.subtitles", "vtskit/subtitles"),
            provides("dvd.bitrate_plan", "vtskit/plan"),
        ])),
        ("dependencies", Json::Arr(vec![])),
        ("external_tools", Json::Arr(vec![])),
        ("not_provided", Json::Arr(vec![
            s("encoding the MPEG-2 program streams (ffmpeg, oncemore)"),
            s("disc images (udfkit)"),
            s("burning a disc"),
            s("a command line beyond this contract (the kit is a Python library)"),
            s("network access of any kind"),
        ])),
        ("tools", Json::Arr(vec![
            tool("vtskit/titleset", "vtskit.titleset.write",
                 "Write a titleset (title and menu VOBs with filled navigation packs, VTS_nn_0.IFO and .BUP) into a \
                  VIDEO_TS folder; menus may hold their last picture, name the menu the Return key leads to, and be 16:9 \
                  with highlights for the letterboxed picture (or, opted out, one button group of up to 36 as 0.4.2 \
                  wrote it); LPCM sound of 16, 20 or 24 bits at 48 or 96 kHz is described as its packets give it"),
            tool("vtskit/vmg", "vtskit.vmg.write",
                 "Write the video manager (VIDEO_TS.IFO, .BUP and the title menu's VOB), its menus as a titleset's"),
            tool("vtskit/subtitles", "vtskit.subtitles.mux",
                 "Add subpicture subtitle streams to a title's program stream, as spumux does"),
            tool("vtskit/plan", "vtskit.plan.plan",
                 "Plan a long programme's video bitrate on DVD-5 or DVD-9 against a quality floor (or report the \
                  shortfall), with a chapter a session from a chapter list"),
        ])),
        ("python_api", s("vtskit.titleset, vtskit.vmg, vtskit.subtitles, vtskit.lang, vtskit.ifo, vtskit.plan")),
        ("execution", obj(vec![
            ("canonical_invocation", Json::Arr(vec![s("python"), s("-m"), s("vtskit"), s("contract"), s("--json")])),
            ("network", Json::Bool(false)),
            ("shell", Json::Bool(false)),
        ])),
    ])
}
