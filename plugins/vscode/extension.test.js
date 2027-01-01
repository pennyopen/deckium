// SPDX-License-Identifier: MPL-2.0
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const Module = require('node:module');

const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'deckium-test-'));
test.after(() => fs.rmSync(dir, { recursive: true, force: true }));
const doc = { fileName: 'main.rs', languageId: 'rust', isDirty: true, uri: 'main.rs' };
const folder = { uri: { scheme: 'file', fsPath: dir } };
const head = { name: 'main', ahead: 1, behind: 2, commit: 'a' };
const git = { getRepository: () => ({ rootUri: dir, state: {
    HEAD: { ...head }, indexChanges: [{uri: 'a'}], workingTreeChanges: [{uri:'a'}, {uri:'b'}],
} }) };
const calls = [];
const api = {
    workspace: { workspaceFolders: [folder], name: '🧪'.repeat(100), getWorkspaceFolder: () => folder },
    window: { activeTextEditor: { document: doc } },
    debug: {}, extensions: { getExtension: () => undefined },
    commands: { executeCommand: (...args) => calls.push(args) },
    ProcessExecution: class { constructor(...args) { this.args = args; } },
    Task: class { constructor(def, scope, label, source, execution) { this.execution = execution; } },
    tasks: { executeTask: task => calls.push(task.execution.args) },
};
const load = Module._load;
Module._load = (name, ...args) => name === 'vscode' ? api : load(name, ...args);
const { snapshot, consume, execute } = require('./extension');
Module._load = load;

test('counts distinct files, detects mixed workspaces, and bounds UTF-8 output', () => {
    fs.writeFileSync(path.join(dir, 'Cargo.toml'), '');
    fs.writeFileSync(path.join(dir, 'package.json'), '{}');
    const info = snapshot(git, { errors: 2, warnings: 1 }, true, false);
    assert.equal(info.tools, 'Cargo');
    assert.equal(info.file, '● main.rs');
    assert.equal(info.changes, 2);
    assert.equal(info.behind, 2);
    assert.ok(Buffer.byteLength(info.workspace) < 60);
    doc.languageId = 'typescript';
    assert.equal(snapshot(git).tools, 'npm');
    doc.languageId = 'rust';
});

test('wrong window, expired input and replay never dispatch', () => {
    const file = path.join(dir, 'command');
    const token = 'a'.repeat(32);
    fs.writeFileSync(file, token + ':quick');
    assert.equal(consume(file, 'b'.repeat(32)), undefined);
    assert.equal(consume(file, token), 'quick');
    assert.equal(consume(file, token), undefined);
    fs.writeFileSync(file, token + ':push');
    fs.utimesSync(file, 0, 0);
    assert.equal(consume(file, token), undefined);
});

test('commands are allowlisted and recheck focus and branch after confirmation', async () => {
    const run = (name, current = () => true) => execute(name, git, current, {});
    await run('git.pushForce');
    await run('terminal', () => false);
    api.window.showWarningMessage = async () => undefined;
    await run('commit');
    let focused = true;
    api.window.showWarningMessage = async (_, options, label) => { focused = false; return label; };
    await run('push', () => focused);
    api.window.showWarningMessage = async (_, options, label) => { head.name = 'other'; return label; };
    await run('pull');
    assert.deepEqual(calls, []);
    api.window.showWarningMessage = async (_, options, label) => label;
    await run('push');
    await run('stage');
    await run('lint');
    await run('split');
    assert.deepEqual(calls, [
        ['git.push', dir], ['git.stageFile', 'main.rs'],
        ['cargo', ['clippy'], {cwd: dir}], ['workbench.action.splitEditor'],
    ]);
});
