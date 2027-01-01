// SPDX-License-Identifier: MPL-2.0
fn render(page, key, d) {
    if !d.contains("workspace") {
        return #{heading: "VS Code", detail: "Waiting for Deckium extension", keys: []};
    }
    // Remember a debug transition even after Back leaves the debug page.
    let was_debugging = page >= 100;
    page %= 100;
    if d.debugging != was_debugging {
        page = if d.debugging { 2 } else { 0 };
        key = -1;
    }
    let cmds = [
        ["prev","next","quick","terminal","git","problems",if d.debugging {"stop"} else {"tools"},"more"],
        ["changes","stage","stageAll","commit","pull","push","branches","home"],
        ["resume","over","into","out","breakpoint","restart","stop","home"],
        ["explorer","search","split","format","extensions",if d.debugging {"controls"} else {"projects"},"preview","home"],
        ["build","run","test","lint","debug","breakpoint","more","home"]
    ];
    let cmd = if key >= 0 { cmds[page][key] } else { "" };
    switch cmd {
        "git" => { page = 1; cmd = ""; }
        "home" => { page = 0; cmd = ""; }
        "more" => { page = 3; cmd = ""; }
        "controls" => { page = 2; cmd = ""; }
        "tools" => { page = 4; cmd = ""; }
    }
    let blue = [84,181,255];
    let mint = [78,201,176];
    let red = [255,104,104];
    let gold = [255,194,81];
    let grey = [142,160,181];
    let labels = [
        ["Prev tab","Next tab","Quick open","Terminal","Git","Problems",if d.debugging {"Stop"} else {"Run / Debug"},"More"],
        ["Changes","Stage file","Stage all","Commit","Pull","Push","Branches","Back"],
        ["Continue","Step over","Step into","Step out","Breakpoint","Restart","Stop","Back"],
        ["Explorer","Search","Split","Format","Extensions",if d.debugging {"Debug"} else {"Projects"},"Live Preview","Back"],
        ["Build",if d.tools == "npm" {"Dev"} else {"Run"},"Test",if d.tools == "Cargo" {"Clippy"} else {"Lint"},"Debug","Breakpoint","More","Back"]
    ];
    let icons = [
        ["←","→","⌕",">_",if d.git {d.changes.to_string()} else {"—"},d.errors.to_string()+" / "+d.warnings,if d.debugging {"■"} else {"▶"},"•••"],
        [d.changes.to_string(),"+","++","✓","↓ "+d.behind,"↑ "+d.ahead,"⑂","←"],
        ["▶","↷","↓","↑","●","↻","■","←"],
        ["▤","⌕","◫","{ }","▦",if d.debugging {"▷"} else {"▣"},if d.preview {"Stop"} else {"Start"},"←"],
        ["⚒","▶","✓","≡","▷","●","•••","←"]
    ];
    let symbols = [
        ["","","search","terminal","","problems","",""],
        ["","","","","","","branch",""],
        ["","","","","","","",""],
        ["files","search","split","","extensions",if d.debugging {""} else {"folder"},"",""],
        ["build","","","","","","",""]
    ];
    let keys = [];
    for i in 0..8 {
        let color = blue;
        let active = false;
        if page == 0 {
            if i == 3 { active = d.terminal; }
            if i == 4 { color = if d.git { mint } else { grey }; }
            if i == 5 { color = if d.errors > 0 { red } else if d.warnings > 0 { gold } else { mint }; }
            if i == 6 { color = if d.debugging {red} else {mint}; active = d.debugging; }
        }
        if page == 1 && i < 7 {
            color = if !d.git {grey} else if i == 4 || i == 5 {gold} else {mint};
        }
        if page == 2 {
            if i == 0 { color = mint; }
            if i == 4 || i == 6 { color = red; }
            if i == 5 { color = gold; }
        }
        if page == 3 && i == 6 {
            active = d.preview;
            color = if d.hasPreview { mint } else { grey };
        }
        if page == 4 && i < 4 {
            color = if d.tools == "" { grey } else { mint };
        }
        let tile = #{label: labels[page][i], value: icons[page][i], accent: color, selected: active};
        if symbols[page][i] != "" { tile.symbol = symbols[page][i]; }
        keys.push(tile);
    }
    let heading = d.workspace;
    if d.branch != "" { heading += " · " + d.branch; }
    let detail = d.file;
    if d.language != "" { detail += " · " + d.language; }
    if page == 1 { detail = if d.git { "Git · ↓ " + d.behind + " incoming · ↑ " + d.ahead + " outgoing" } else { "No Git repository" }; }
    if page == 2 { detail = "Debug · " + d.debugName; }
    if page == 4 { detail = if d.tools == "" { "Run and debug" } else { d.tools + " · Run and debug" }; }
    let result = #{heading: heading, detail: detail, keys: keys, page: page + (if d.debugging {100} else {0})};
    if cmd != "" { result.command = cmd; }
    result
}
