// SPDX-License-Identifier: MPL-2.0
'use strict';

const vscode = require('vscode');
const fs = require('node:fs');
const path = require('node:path');
const http = require('node:http');
const { randomBytes } = require('node:crypto');
const { window, workspace, commands } = vscode;
const previewId = 'ms-vscode.live-server';
const actions = new Map(Object.entries({
    prev: 'workbench.action.previousEditor',
    next: 'workbench.action.nextEditor',
    quick: 'workbench.action.quickOpen',
    terminal: 'workbench.action.terminal.toggleTerminal',
    problems: 'workbench.actions.view.problems',
    changes: 'workbench.view.scm',
    explorer: 'workbench.view.explorer',
    search: 'workbench.view.search',
    split: 'workbench.action.splitEditor',
    format: 'editor.action.formatDocument',
    extensions: 'workbench.view.extensions',
    projects: 'workbench.action.openRecent',
    debug: 'workbench.action.debug.start',
    resume: 'workbench.action.debug.continue',
    over: 'workbench.action.debug.stepOver',
    into: 'workbench.action.debug.stepInto',
    out: 'workbench.action.debug.stepOut',
    restart: 'workbench.action.debug.restart',
    stop: 'workbench.action.debug.stop',
    breakpoint: 'editor.debug.action.toggleBreakpoint',
}));
const gitActions = new Map(Object.entries({
    stage: ['stageFile', 'Stage file'], stageAll: ['stageAll', 'Stage all'],
    commit: ['commitStaged', 'Commit staged changes'], branches: ['checkout', 'Switch branch'],
    pull: ['pull', 'Pull'], push: ['push', 'Push'],
}));
const tasks = new Map(Object.entries({
    build: ['build', 'build'], run: ['run', 'dev'], test: ['test', 'test'], lint: ['clippy', 'lint'],
}));

// Bound by UTF-8 bytes, including names with multi-byte characters.
function compact(text, max = 54) {
    let result = '';
    for (const ch of (text || '').replace(/[\x00-\x1f\x7f]/g, ' ')) {
        if (Buffer.byteLength(result + ch) > max) return result + '…';
        result += ch;
    }
    return result;
}

function project(git) {
    const doc = window.activeTextEditor?.document;
    const folders = workspace.workspaceFolders || [];
    const folder = (doc && workspace.getWorkspaceFolder(doc.uri)) || (folders.length === 1 && folders[0]);
    const repo = (doc && git?.getRepository(doc.uri)) || (folder && git?.getRepository(folder.uri));
    let tools = '';
    if (folder && folder.uri.scheme === 'file') {
        const has = name => fs.existsSync(path.join(folder.uri.fsPath, name));
        const cargo = has('Cargo.toml');
        const web = has('package.json');
        if (cargo && (!web || doc?.languageId === 'rust' || path.basename(doc?.fileName || '') === 'Cargo.toml')) tools = 'Cargo';
        else if (web) tools = 'npm';
    }
    return { doc, folder, repo, tools };
}

function snapshot(git, diagnostics, terminal, preview) {
    const { doc, repo, tools } = project(git);
    const state = repo?.state;
    const head = state?.HEAD;
    const changed = new Set();
    for (const group of ['workingTreeChanges', 'indexChanges', 'mergeChanges', 'untrackedChanges']) {
        for (const change of state?.[group] || []) changed.add(change.uri.toString());
    }
    const debug = vscode.debug.activeDebugSession;
    return {
        workspace: compact(workspace.name || 'VS Code'),
        branch: compact(head?.name || head?.commit?.slice(0, 8)),
        file: doc ? (doc.isDirty ? '● ' : '') + compact(path.basename(doc.fileName), 72) : 'No active file',
        language: compact(doc?.languageId, 32),
        git: !!repo, changes: changed.size, ahead: head?.ahead || 0, behind: head?.behind || 0,
        ...diagnostics, debugging: !!debug, debugName: compact(debug?.name),
        hasPreview: !!vscode.extensions.getExtension(previewId), preview, terminal, tools,
    };
}

// Live Preview has no exported status API. Check its injected script endpoint
// only on the configured loopback port while the extension is active.
function previewRunning() {
    if (!vscode.extensions.getExtension(previewId)?.isActive) return Promise.resolve(false);
    const config = workspace.getConfiguration('livePreview');
    const host = config.get('hostIP', '127.0.0.1');
    const port = config.get('portNumber', 3000);
    if (!['127.0.0.1', 'localhost', '::1'].includes(host) ||
        !Number.isInteger(port) || port < 1 || port > 65535) return Promise.resolve(false);
    return new Promise(resolve => {
        const req = http.get({ host, port, path: '/___vscode_livepreview_injected_script' }, res => {
            resolve(res.statusCode === 200 && /javascript/.test(res.headers['content-type'] || ''));
            res.destroy();
        });
        req.setTimeout(500, () => req.destroy());
        req.on('error', () => resolve(false));
    });
}

async function execute(name, git, current, ui) {
    if (!current()) return;
    if (actions.has(name)) {
        await commands.executeCommand(actions.get(name));
        if (name === 'terminal') ui.terminal = !ui.terminal;
        if (name === 'problems') ui.terminal = false;
        return;
    }
    if (name === 'preview') {
        if (!vscode.extensions.getExtension(previewId)) throw Error('Install Microsoft Live Preview first.');
        const running = await previewRunning();
        ui.preview = running;
        if (current()) await commands.executeCommand(running ? 'livePreview.end' : 'livePreview.start');
        return;
    }
    if (!gitActions.has(name) && !tasks.has(name)) return;
    const { doc, repo, folder, tools } = project(git);
    if (gitActions.has(name)) {
        if (!repo) throw Error('Open a file in a Git repository first.');
        if (name === 'stage' && !doc) throw Error('Open a file to stage.');
        const [action, label] = gitActions.get(name);
        const head = repo.state.HEAD;
        const target = name === 'stage' ? doc.fileName : repo.rootUri.fsPath;
        const confirm = await window.showWarningMessage(label + '?', {
            modal: true, detail: target + ' · ' + (head?.name || 'detached HEAD')
        }, label);
        if (confirm !== label || !current()) return;
        const latest = project(git).repo;
        if (repo.rootUri.toString() !== latest?.rootUri.toString() ||
            head?.name !== latest.state.HEAD?.name || head?.commit !== latest.state.HEAD?.commit) return;
        return commands.executeCommand('git.' + action, name === 'stage' ? doc.uri : repo.rootUri);
    }
    if (tasks.has(name)) {
        if (!tools) throw Error('Open a project containing Cargo.toml or package.json.');
        const cargo = tools === 'Cargo';
        const script = tasks.get(name)[cargo ? 0 : 1];
        const binary = cargo ? 'cargo' : 'npm';
        const args = cargo ? [script] : ['run', script];
        const title = [binary, ...args].join(' ');
        const confirm = await window.showWarningMessage('Run ' + title + '?',
            { modal: true, detail: folder.uri.fsPath }, 'Run');
        if (confirm !== 'Run' || !current() || project(git).folder?.uri.toString() !== folder.uri.toString()) return;
        const task = new vscode.Task({ type: 'deckium', script }, folder, title, 'Deckium',
            new vscode.ProcessExecution(binary, args, { cwd: folder.uri.fsPath }));
        await vscode.tasks.executeTask(task);
        ui.terminal = true;
    }
}

function fresh(file, age, size) {
    const stat = fs.lstatSync(file, { throwIfNoEntry: false });
    if (!stat?.isFile() || stat.size > size) return false;
    const elapsed = Date.now() - stat.mtimeMs;
    return elapsed >= -100 && elapsed < age;
}

function consume(file, session) {
    if (!fresh(file, 1000, 97)) return;
    const input = fs.readFileSync(file, 'utf8');
    if (!input.startsWith(session + ':')) return;
    fs.unlinkSync(file);
    return input.slice(33);
}

function activate(context) {
    const base = process.env.XDG_DATA_HOME;
    const dir = path.join(path.isAbsolute(base || '') ? base : path.join(require('node:os').homedir(),
        '.local/share'), 'deckium', 'data', 'vscode');
    fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
    const heartbeat = path.join(dir, 'active');
    const command = path.join(dir, 'command');
    const state = path.join(dir, 'editor.json');
    let session, git, busy = false, previous, nextPublish = 0, nextPreview = 0;
    let diagnostics, disposed = false;
    const ui = { terminal: false, preview: false };
    const focused = () => !disposed && workspace.isTrusted && window.state.focused;
    const active = () => focused() && fresh(heartbeat, 4500, 1);
    const reset = () => { session = undefined; nextPublish = 0; };
    function tick() {
        if (!active()) { reset(); return; }
        if (!session) {
            session = randomBytes(16).toString('hex');
            previous = undefined;
            diagnostics = undefined;
        }
        const token = session;
        const current = () => session === token && active();
        const name = consume(command, token);
        if (name && !busy) {
            busy = true;
            execute(name, git, current, ui)
                .catch(err => window.showErrorMessage('Deckium: ' + err.message))
                .finally(() => { busy = false; nextPublish = 0; });
        }
        const now = Date.now();
        if (now < nextPublish) return;
        nextPublish = now + 250;
        if (!diagnostics) {
            diagnostics = { errors: 0, warnings: 0 };
            for (const [, list] of vscode.languages.getDiagnostics()) {
                for (const item of list) {
                    if (item.severity === vscode.DiagnosticSeverity.Error) diagnostics.errors++;
                    if (item.severity === vscode.DiagnosticSeverity.Warning) diagnostics.warnings++;
                }
            }
        }
        if (now >= nextPreview) {
            nextPreview = now + 2000;
            previewRunning().then(on => { if (current()) ui.preview = on; });
        }
        const json = JSON.stringify({ session, ...snapshot(git, diagnostics, ui.terminal, ui.preview) });
        if (json !== previous || !fresh(state, 1000, 16384)) {
            const tmp = state + '.' + token;
            fs.writeFileSync(tmp, json, { mode: 0o600 });
            fs.renameSync(tmp, state);
            previous = json;
        }
    }
    function poll() {
        try { tick(); }
        catch (error) {
            reset();
            if (error.code !== 'ENOENT') console.warn('Deckium:', error.message);
        }
    }
    const timer = setInterval(poll, 100);
    context.subscriptions.push(
        { dispose() { disposed = true; clearInterval(timer); } },
        window.onDidChangeWindowState(() => { if (!focused()) reset(); poll(); }),
        window.onDidChangeActiveTextEditor(reset),
        window.onDidCloseTerminal(() => { if (!window.terminals.length) ui.terminal = false; }),
        vscode.languages.onDidChangeDiagnostics(() => { diagnostics = undefined; }),
    );
    vscode.extensions.getExtension('vscode.git')?.activate()
        .then(api => { if (!disposed && api.enabled) git = api.getAPI(1); }, err => console.warn('Deckium Git:', err));
    poll();
}

module.exports = { activate, snapshot, execute, consume };
