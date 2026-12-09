const vscode = require('vscode');
const { spawn } = require('node:child_process');
const { randomBytes } = require('node:crypto');

function activate(context) {
    const output = vscode.window.createOutputChannel('Studio IA');
    let activeRun;
    let view;
    let transcript = '';

    function append(text) {
        output.append(text);
        transcript = (transcript + text).slice(-180000);
        void view?.webview.postMessage({ type: 'log', text: transcript });
    }

    function resolveWebviewView(current) {
        view = current;
        current.webview.options = { enableScripts: true, localResourceRoots: [] };
        current.webview.html = panelHtml();
        const listener = current.webview.onDidReceiveMessage(async (message) => {
            if (message?.type === 'ready') {
                void current.webview.postMessage({ type: 'log', text: transcript });
                void current.webview.postMessage({ type: 'busy', value: !!activeRun });
                return;
            }
            if (message?.type === 'output') {
                output.show(true);
                return;
            }
            if (message?.type !== 'run' || activeRun) return;
            if (!vscode.workspace.isTrusted) {
                void vscode.window.showWarningMessage('Studio IA nécessite un espace de travail approuvé.');
                return;
            }
            const task = typeof message.task === 'string' ? message.task.trim() : '';
            if (!task || task.length > 12000) return;
            const folders = (vscode.workspace.workspaceFolders ?? []).filter(({ uri }) => uri.scheme === 'file');
            if (!folders.length) {
                append('Ouvre un dossier local dans Cursor pour lancer une tâche.\n');
                return;
            }
            const editor = vscode.window.activeTextEditor;
            const selected = editor && vscode.workspace.getWorkspaceFolder(editor.document.uri);
            let folder = selected && folders.find(({ uri }) => uri.toString() === selected.uri.toString());
            if (!folder && folders.length > 1) {
                folder = (await vscode.window.showQuickPick(folders.map((item) => ({
                    label: item.name, description: item.uri.fsPath, item
                })), { placeHolder: 'Choisis le dossier de travail' }))?.item;
                if (!folder) return;
            }
            if (activeRun) return;
            folder ??= folders[0];

            transcript = '';
            output.clear();
            append(folder.uri.fsPath + '\n\n');
            const runner = vscode.Uri.joinPath(context.extensionUri, 'run-extension.ps1').fsPath;
            const child = spawn('powershell.exe', ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', runner], {
                cwd: folder.uri.fsPath,
                env: { ...process.env, STUDIO_IA_TASK: task, STUDIO_IA_APPLY: message.apply === true ? '1' : '0' },
                windowsHide: true
            });
            activeRun = child;
            void view?.webview.postMessage({ type: 'busy', value: true });
            child.stdout.setEncoding('utf8').on('data', append);
            child.stderr.setEncoding('utf8').on('data', append);
            child.once('error', (error) => append(error.message + '\n'));
            child.once('close', (code) => {
                activeRun = undefined;
                append(code === 0 ? '\nTâche terminée.\n' : '\nLa tâche a échoué.\n');
                void view?.webview.postMessage({ type: 'busy', value: false });
            });
        });
        current.onDidDispose(() => {
            listener.dispose();
            if (view === current) view = undefined;
        });
    }

    context.subscriptions.push(output, vscode.window.registerWebviewViewProvider('studio-ia.panel', { resolveWebviewView }, {
        webviewOptions: { retainContextWhenHidden: true }
    }));
}

function panelHtml() {
    const nonce = randomBytes(18).toString('base64');
    return `<!doctype html>
<html lang="fr"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'nonce-${nonce}'; script-src 'nonce-${nonce}'">
<style nonce="${nonce}">
body { padding: 14px; color: var(--vscode-foreground); font: var(--vscode-font-size) var(--vscode-font-family); }
form { display: grid; gap: 12px; }
textarea, pre { background: var(--vscode-input-background); color: var(--vscode-input-foreground); border: 1px solid var(--vscode-input-border, transparent); }
textarea { min-height: 105px; padding: 9px; resize: vertical; font: inherit; }
button { padding: 7px 10px; cursor: pointer; border: 0; background: var(--vscode-button-background); color: var(--vscode-button-foreground); }
button:disabled { opacity: .6; cursor: default; }
pre { white-space: pre-wrap; overflow-wrap: anywhere; padding: 10px; min-height: 100px; }
.actions { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
</style></head><body>
<form>
<label for="task">Tâche pour Studio IA</label>
<textarea id="task" maxlength="12000" required></textarea>
<label><input id="apply" type="checkbox"> Autoriser Codex à modifier le projet</label>
<div class="actions"><button id="run">Lancer</button><button type="button" id="output">Ouvrir les journaux</button></div>
<div id="status" role="status"></div>
</form>
<pre id="log" aria-label="Résultats des agents"></pre>
<script nonce="${nonce}">
const api = acquireVsCodeApi();
const form = document.querySelector('form');
const task = document.querySelector('#task');
const apply = document.querySelector('#apply');
const run = document.querySelector('#run');
const log = document.querySelector('#log');
const status = document.querySelector('#status');
form.addEventListener('submit', (event) => {
    event.preventDefault();
    if (task.value.trim()) api.postMessage({type:'run', task:task.value, apply:apply.checked});
});
document.querySelector('#output').addEventListener('click', () => api.postMessage({type:'output'}));
window.addEventListener('message', ({data}) => {
    if (data.type === 'log') log.textContent = data.text;
    if (data.type === 'busy') {
        run.disabled = data.value;
        status.textContent = data.value ? 'Studio IA en cours…' : '';
    }
});
api.postMessage({type:'ready'});
</script></body></html>`;
}

module.exports = { activate };
