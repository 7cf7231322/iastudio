const { DatabaseSync } = require('node:sqlite');
const { TextDecoder } = require('node:util');

const decoder = new TextDecoder('utf-8', { fatal: true });

function fields(bytes, wanted) {
    let offset = 0;
    const values = [];
    function readVarint() {
        let value = 0;
        for (let shift = 0; shift < 70 && offset < bytes.length; shift += 7) {
            const byte = bytes[offset++];
            if (shift < 49) value += (byte & 127) * 2 ** shift;
            if (byte < 128) return value;
        }
        throw new Error('Séquence binaire incomplète.');
    }

    while (offset < bytes.length) {
        const tag = readVarint();
        const type = tag % 8;
        if (type === 0) readVarint();
        else if (type === 1) offset += 8;
        else if (type === 5) offset += 4;
        else if (type === 2) {
            const length = readVarint();
            if (offset + length > bytes.length) throw new Error('Champ binaire incomplet.');
            if (Math.floor(tag / 8) === wanted) values.push(bytes.subarray(offset, offset + length));
            offset += length;
        } else {
            throw new Error('Format binaire inconnu.');
        }
        if (offset > bytes.length) throw new Error('Champ binaire incomplet.');
    }
    return values;
}

function atPath(bytes, ...path) {
    return path.reduce((blocks, field) => blocks.flatMap(block => fields(block, field)), [bytes]);
}

function decodeMessage(row) {
    const user = row.step_type === 14;
    const path = user ? [19, 3, 1] : [20, 1];
    let blocks = atPath(row.step_payload, ...path);
    if (!blocks.length && user) blocks = atPath(row.step_payload, 19, 2);
    const text = blocks.map(block => decoder.decode(block)).join('\n').replace(/^\/plan\s+/u, '').trim();
    return text ? { role: user ? 'user' : 'assistant', content: text.slice(0, 12000) } : null;
}

try {
    const db = new DatabaseSync(process.argv[2], { readOnly: true });
    try {
        db.exec('PRAGMA trusted_schema = OFF; PRAGMA query_only = ON;');
        const rows = db.prepare(`
            SELECT idx, step_type, step_payload FROM (
                SELECT idx, step_type, step_payload FROM steps
                WHERE step_type IN (14, 15) AND step_format = 0
                    AND length(step_payload) <= 2097152
                ORDER BY idx DESC LIMIT 200
            ) ORDER BY idx
        `).all();
        const messages = [];
        for (const row of rows) {
            try {
                const message = decodeMessage(row);
                if (message) messages.push(message);
            } catch {
                // Skip a message whose stored binary layout cannot be decoded.
            }
        }
        process.stdout.write(JSON.stringify(messages));
    } finally {
        db.close();
    }
} catch {
    process.stderr.write('Impossible de lire ce format de base Antigravity.');
    process.exitCode = 1;
}
