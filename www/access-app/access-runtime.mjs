// SPDX-License-Identifier: AGPL-3.0-only
// Sandboxed Access Macro / VBA / Expression interpreter (no eval, no new Function).

const MAX_STEPS = 250_000;
const MAX_MACRO_DEPTH = 32;
const MAX_CALL_DEPTH = 32;

const ACCESS_CONSTANTS = new Map([
  ['accmdcopy', 190],
  ['acformbar', 0],
  ['aceditmenu', 1],
  ['acmenuver70', 70],
  ['acsyscmdaccessver', 7],
  ['acsaveprompt', 0],
  ['acsaveyes', 1],
  ['acsaveno', 2],
  ['acfirst', 2],
  ['aclast', 3],
  ['acnext', 1],
  ['acprevious', 0],
  ['acnewrec', 5],
  ['acform', 2],
  ['acreport', 3],
  ['acquery', 1],
  ['actable', 0],
  ['acnormal', 0],
  ['acreadOnly'.toLowerCase(), 2],
  ['acformedit', 1],
  ['acformadd', 0],
  ['acwindowNormal'.toLowerCase(), 0],
  ['adopenstatic', 3],
  ['adlockoptimistic', 3],
]);

export function looseIdent(name) {
  if (typeof name !== 'string') return '';
  const trimmed = name.trim();
  const m = /^\[([^\]]+)\]$/.exec(trimmed);
  return (m ? m[1] : trimmed).toLowerCase();
}

export function bgrToCssColor(val) {
  if (typeof val !== 'number' || !Number.isFinite(val) || val < 0) return null;
  const n = Math.trunc(val);
  if (n > 0xffffff) return null;
  const r = n & 0xff;
  const g = (n >> 8) & 0xff;
  const b = (n >> 16) & 0xff;
  return `rgb(${r}, ${g}, ${b})`;
}

export function nz(value, fallback = '') {
  return value === null || value === undefined ? fallback : value;
}

export function isNullOrEmpty(value) {
  return value === null || value === undefined || value === '';
}

export function toAccessScalar(value) {
  if (value === null || value === undefined) return { t: 'Null' };
  if (typeof value === 'boolean') return { t: 'Bool', v: value };
  if (typeof value === 'number') {
    if (!Number.isFinite(value)) return { t: 'Null' };
    return Number.isSafeInteger(value) ? { t: 'Int', v: value } : { t: 'Float', v: value };
  }
  if (value instanceof Uint8Array) {
    let hex = '';
    const limit = Math.min(value.length, 1024);
    for (let i = 0; i < limit; i++) hex += value[i].toString(16).padStart(2, '0');
    return { t: 'Text', v: hex };
  }
  return { t: 'Text', v: String(value) };
}

export function fromAccessScalar(scalar) {
  if (!scalar || typeof scalar !== 'object') return scalar ?? null;
  if (scalar.t === 'Null' || scalar.t === 'Empty') return null;
  return scalar.v ?? null;
}

function toNum(value) {
  if (typeof value === 'number') return Number.isFinite(value) ? value : 0;
  if (typeof value === 'boolean') return value ? -1 : 0;
  if (value === null || value === undefined || value === '') return 0;
  const s = String(value).trim();
  if (/^&h[0-9a-f]+$/i.test(s)) return parseInt(s.slice(2), 16);
  const n = Number(s);
  return Number.isFinite(n) ? n : 0;
}

function toStr(value) {
  if (value === null || value === undefined) return '';
  return String(value);
}

function vbaTruthy(value) {
  if (value === null || value === undefined) return false;
  if (typeof value === 'boolean') return value;
  if (typeof value === 'number') return value !== 0 && !Number.isNaN(value);
  const s = String(value).trim().toLowerCase();
  return s !== '' && s !== '0' && s !== 'false';
}

function vbaEq(a, b) {
  if (a === null || a === undefined || b === null || b === undefined) {
    return (a === null || a === undefined) && (b === null || b === undefined);
  }
  if (typeof a === 'number' && typeof b === 'number') return a === b;
  if (typeof a === 'boolean' || typeof b === 'boolean') return vbaTruthy(a) === vbaTruthy(b);
  return String(a).toLowerCase() === String(b).toLowerCase();
}

function vbaCmp(a, b) {
  if (a === null || a === undefined) return b === null || b === undefined ? 0 : -1;
  if (b === null || b === undefined) return 1;
  if (typeof a === 'number' && typeof b === 'number') return a < b ? -1 : a > b ? 1 : 0;
  const na = typeof a === 'string' && /^[+-]?\d+(?:\.\d+)?$/.test(a.trim()) ? Number(a) : NaN;
  const nb = typeof b === 'string' && /^[+-]?\d+(?:\.\d+)?$/.test(b.trim()) ? Number(b) : NaN;
  if (Number.isFinite(na) && Number.isFinite(nb)) return na < nb ? -1 : na > nb ? 1 : 0;
  const sa = String(a).toLowerCase();
  const sb = String(b).toLowerCase();
  return sa < sb ? -1 : sa > sb ? 1 : 0;
}

export function evaluateAccessLike(text, pattern) {
  if (text === null || text === undefined) return false;
  const s = String(text);
  const p = String(pattern ?? '');
  const atoms = compileAccessLike(p);
  if (atoms === null) return false;
  return matchAccessLike(s, atoms);
}

function foldCase(ch) {
  return ch.toLowerCase();
}

function sameChar(a, b) {
  return a === b || foldCase(a) === foldCase(b);
}

function compileAccessLike(pattern) {
  const atoms = [];
  for (let i = 0; i < pattern.length; i++) {
    const ch = pattern[i];
    if (ch === '*' || ch === '%') atoms.push({ kind: 'star' });
    else if (ch === '?' || ch === '_') atoms.push({ kind: 'any' });
    else if (ch === '#') atoms.push({ kind: 'digit' });
    else if (ch === '[') {
      const end = pattern.indexOf(']', i + 1);
      if (end > i + 1) {
        const cls = pattern.slice(i + 1, end);
        const compiled = compileAccessLikeClass(cls);
        if (compiled === null) return null;
        atoms.push(compiled);
        i = end;
      } else {
        atoms.push({ kind: 'lit', ch: '[' });
      }
    } else {
      atoms.push({ kind: 'lit', ch });
    }
  }
  return atoms;
}

function compileAccessLikeClass(cls) {
  let negated = false;
  let body = cls;
  if (body.startsWith('!')) {
    negated = true;
    body = body.slice(1);
  } else if (body.startsWith('^')) {
    negated = true;
    body = body.slice(1);
  }
  // A trailing backslash escapes the closing bracket in the old RegExp form,
  // which made the pattern invalid and the comparison false.
  let slashes = 0;
  for (let i = body.length - 1; i >= 0 && body[i] === '\\'; i--) slashes++;
  if (slashes % 2 === 1) return null;
  const ranges = [];
  for (let i = 0; i < body.length; i++) {
    if (body[i] === '\\' && i + 1 < body.length) {
      ranges.push([body[i + 1], body[i + 1]]);
      i++;
      continue;
    }
    if (i + 2 < body.length && body[i + 1] === '-' && body[i + 2] !== ']') {
      const from = body[i];
      const to = body[i + 2];
      if (from > to) return null;
      ranges.push([from, to]);
      i += 2;
      continue;
    }
    ranges.push([body[i], body[i]]);
  }
  return { kind: 'class', negated, ranges };
}

function classMatches(atom, ch) {
  const folded = foldCase(ch);
  let hit = false;
  for (const [from, to] of atom.ranges) {
    const a = foldCase(from);
    const b = foldCase(to);
    if ((ch >= from && ch <= to) || (folded >= a && folded <= b) || (ch >= a && ch <= b)) {
      hit = true;
      break;
    }
  }
  return atom.negated ? !hit : hit;
}

function atomMatches(atom, ch) {
  if (atom.kind === 'any') return true;
  if (atom.kind === 'digit') return ch >= '0' && ch <= '9';
  if (atom.kind === 'lit') return sameChar(atom.ch, ch);
  if (atom.kind === 'class') return classMatches(atom, ch);
  return false;
}

function matchAccessLike(text, atoms) {
  const n = text.length;
  const m = atoms.length;
  let prev = new Array(m + 1).fill(false);
  prev[0] = true;
  for (let j = 1; j <= m; j++) {
    if (atoms[j - 1].kind === 'star') prev[j] = prev[j - 1];
  }
  for (let i = 1; i <= n; i++) {
    const cur = new Array(m + 1).fill(false);
    const ch = text[i - 1];
    for (let j = 1; j <= m; j++) {
      const atom = atoms[j - 1];
      if (atom.kind === 'star') cur[j] = cur[j - 1] || prev[j];
      else cur[j] = prev[j - 1] && atomMatches(atom, ch);
    }
    prev = cur;
  }
  return prev[m];
}

export function repairCp932FormName(raw, knownForms = []) {
  if (typeof raw !== 'string' || !raw) return raw;
  if (knownForms.some(f => looseIdent(f) === looseIdent(raw))) return raw;
  const bytes = new Uint8Array(raw.length * 2);
  for (let i = 0; i < raw.length; i++) {
    const code = raw.charCodeAt(i);
    bytes[i * 2] = code & 0xff;
    bytes[i * 2 + 1] = (code >> 8) & 0xff;
  }
  try {
    const decoded = new TextDecoder('shift_jis').decode(bytes);
    const first = decoded.split('\0').map(s => s.trim()).find(Boolean);
    if (first) {
      const hit = knownForms.find(f => looseIdent(f) === looseIdent(first));
      if (hit) return hit;
    }
  } catch {
    // ignore decoding error
  }
  return raw;
}

function isIdentStart(ch) {
  return ch !== undefined && (/[A-Za-z_]/.test(ch) || ch.charCodeAt(0) > 127);
}
function isIdentPart(ch) {
  return ch !== undefined && (/[A-Za-z0-9_]/.test(ch) || ch.charCodeAt(0) > 127);
}

export function normalizeAccessSql(sql) {
  if (typeof sql !== 'string') return '';
  let out = '';
  let i = 0;
  let inSingle = false;
  let likeNext = false;
  while (i < sql.length) {
    const ch = sql[i];
    if (inSingle) {
      if (ch === "'") {
        if (sql[i + 1] === "'") {
          out += "''";
          i += 2;
          continue;
        }
        inSingle = false;
        out += "'";
        i++;
        continue;
      }
      if (likeNext && ch === '*') out += '%';
      else if (likeNext && ch === '?') out += '_';
      else out += ch;
      i++;
      continue;
    }
    if (ch === "'") {
      inSingle = true;
      out += "'";
      i++;
      continue;
    }
    if (ch === '"') {
      let lit = '';
      i++;
      while (i < sql.length) {
        if (sql[i] === '"') {
          if (sql[i + 1] === '"') {
            lit += '"';
            i += 2;
            continue;
          }
          i++;
          break;
        }
        lit += sql[i++];
      }
      if (likeNext) {
        lit = lit.replaceAll('*', '%').replaceAll('?', '_');
      }
      out += "'" + lit.replaceAll("'", "''") + "'";
      likeNext = false;
      continue;
    }
    if (ch === '[') {
      const end = sql.indexOf(']', i + 1);
      if (end > i) {
        const inner = sql.slice(i + 1, end);
        out += '"' + inner.replaceAll('"', '""') + '"';
        i = end + 1;
        likeNext = false;
        continue;
      }
    }
    if (ch === '&' && !/[Hh]/.test(sql[i + 1] ?? '')) {
      out += '||';
      i++;
      continue;
    }
    if (ch === '|' && sql[i + 1] === '|') {
      out += '||';
      i += 2;
      continue;
    }
    if (ch === '?' && likeNext) {
      out += '?';
      i++;
      continue;
    }
    if (isIdentStart(ch)) {
      let j = i + 1;
      while (j < sql.length && isIdentPart(sql[j])) j++;
      const word = sql.slice(i, j);
      const low = word.toLowerCase();
      if (low === 'like') {
        out += 'LIKE';
        likeNext = true;
        i = j;
        continue;
      }
      if (low === 'nz' && sql[j] === '(') {
        // Rewrite Nz(x) -> COALESCE(x, '') or Nz(x, y) -> COALESCE(x, y)
        const close = findMatchingParen(sql, j);
        if (close !== -1) {
          const inner = sql.slice(j + 1, close);
          const args = splitTopLevelArgs(inner);
          if (args.length === 1) {
            out += `COALESCE(${normalizeAccessSql(args[0].trim())}, '')`;
            i = close + 1;
            likeNext = false;
            continue;
          }
          if (args.length === 2) {
            out += `COALESCE(${normalizeAccessSql(args[0].trim())}, ${normalizeAccessSql(args[1].trim())})`;
            i = close + 1;
            likeNext = false;
            continue;
          }
        }
      }
      out += word;
      if (low !== 'not') likeNext = false;
      i = j;
      continue;
    }
    if (!/\s/.test(ch)) likeNext = false;
    out += ch;
    i++;
  }
  return out;
}

function findMatchingParen(s, openIdx) {
  let depth = 0;
  let inSingle = false;
  let inDouble = false;
  for (let i = openIdx; i < s.length; i++) {
    const ch = s[i];
    if (inSingle) {
      if (ch === "'") {
        if (s[i + 1] === "'") i++;
        else inSingle = false;
      }
      continue;
    }
    if (inDouble) {
      if (ch === '"') {
        if (s[i + 1] === '"') i++;
        else inDouble = false;
      }
      continue;
    }
    if (ch === "'") inSingle = true;
    else if (ch === '"') inDouble = true;
    else if (ch === '(') depth++;
    else if (ch === ')') {
      depth--;
      if (depth === 0) return i;
    }
  }
  return -1;
}

function splitTopLevelArgs(inner) {
  const args = [];
  let start = 0;
  let depth = 0;
  let inSingle = false;
  let inDouble = false;
  for (let i = 0; i < inner.length; i++) {
    const ch = inner[i];
    if (inSingle) {
      if (ch === "'") {
        if (inner[i + 1] === "'") i++;
        else inSingle = false;
      }
      continue;
    }
    if (inDouble) {
      if (ch === '"') {
        if (inner[i + 1] === '"') i++;
        else inDouble = false;
      }
      continue;
    }
    if (ch === "'") inSingle = true;
    else if (ch === '"') inDouble = true;
    else if (ch === '(') depth++;
    else if (ch === ')') depth = Math.max(0, depth - 1);
    else if (ch === ',' && depth === 0) {
      args.push(inner.slice(start, i));
      start = i + 1;
    }
  }
  if (inner.trim() !== '' || args.length > 0) args.push(inner.slice(start));
  return args;
}

// ---------- Expression Tokenizer & Recursive-Descent Parser ----------

function tokenizeExpr(input, { singleQuoteString = false } = {}) {
  const tokens = [];
  let i = 0;
  while (i < input.length) {
    const ch = input[i];
    if (/\s/.test(ch)) {
      i++;
      continue;
    }
    if (ch === '"') {
      let s = '';
      i++;
      while (i < input.length) {
        if (input[i] === '"') {
          if (input[i + 1] === '"') {
            s += '"';
            i += 2;
            continue;
          }
          i++;
          break;
        }
        s += input[i++];
      }
      tokens.push({ t: 'str', v: s });
      continue;
    }
    if (ch === "'" && singleQuoteString) {
      let s = '';
      i++;
      while (i < input.length) {
        if (input[i] === "'") {
          if (input[i + 1] === "'") {
            s += "'";
            i += 2;
            continue;
          }
          i++;
          break;
        }
        s += input[i++];
      }
      tokens.push({ t: 'str', v: s });
      continue;
    }
    if (ch === '#') {
      const end = input.indexOf('#', i + 1);
      if (end > i) {
        tokens.push({ t: 'str', v: input.slice(i + 1, end) });
        i = end + 1;
        continue;
      }
    }
    if (ch === '&' && /[Hh]/.test(input[i + 1] ?? '')) {
      let j = i + 2;
      while (j < input.length && /[0-9A-Fa-f]/.test(input[j])) j++;
      if (input[j] === '&') j++;
      tokens.push({ t: 'num', v: parseInt(input.slice(i + 2, j).replace(/&$/, ''), 16) || 0 });
      i = j;
      continue;
    }
    if (ch === '[') {
      const end = input.indexOf(']', i + 1);
      if (end > i) {
        tokens.push({ t: 'ident', v: input.slice(i + 1, end), bracketed: true });
        i = end + 1;
        continue;
      }
    }
    if (/[0-9]/.test(ch)) {
      let j = i;
      while (j < input.length && /[0-9.]/.test(input[j])) j++;
      tokens.push({ t: 'num', v: Number(input.slice(i, j)) });
      i = j;
      continue;
    }
    const two = input.slice(i, i + 2);
    if (['<>', '<=', '>='].includes(two)) {
      tokens.push({ t: 'op', v: two });
      i += 2;
      continue;
    }
    if ('=!.,()+-*/\\&<>:'.includes(ch)) {
      tokens.push({ t: 'op', v: ch });
      i++;
      continue;
    }
    if (isIdentStart(ch)) {
      let j = i + 1;
      while (j < input.length && isIdentPart(input[j])) j++;
      tokens.push({ t: 'ident', v: input.slice(i, j), bracketed: false });
      i = j;
      continue;
    }
    // Skip unknown punctuation safely
    i++;
  }
  return tokens;
}

function parseExpr(input, opts = {}) {
  const tokens = tokenizeExpr(input, opts);
  let pos = 0;
  const peek = (k = 0) => tokens[pos + k];
  const eat = () => tokens[pos++];
  const isKw = (tok, kw) => tok && tok.t === 'ident' && !tok.bracketed && tok.v.toLowerCase() === kw;
  const isOp = (tok, op) => tok && tok.t === 'op' && tok.v === op;

  function parseOr() {
    let left = parseAnd();
    while (isKw(peek(), 'or')) {
      eat();
      left = { type: 'bin', op: 'or', left, right: parseAnd() };
    }
    return left;
  }
  function parseAnd() {
    let left = parseNot();
    while (isKw(peek(), 'and')) {
      eat();
      left = { type: 'bin', op: 'and', left, right: parseNot() };
    }
    return left;
  }
  function parseNot() {
    if (isKw(peek(), 'not')) {
      eat();
      return { type: 'un', op: 'not', expr: parseNot() };
    }
    return parseCmp();
  }
  function parseCmp() {
    let left = parseConcat();
    while (peek()) {
      const p = peek();
      if (isOp(p, '=') || isOp(p, '<>') || isOp(p, '<') || isOp(p, '<=') || isOp(p, '>') || isOp(p, '>=')) {
        eat();
        left = { type: 'bin', op: p.v, left, right: parseConcat() };
      } else if (isKw(p, 'like')) {
        eat();
        left = { type: 'bin', op: 'like', left, right: parseConcat() };
      } else if (isKw(p, 'is')) {
        eat();
        const neg = isKw(peek(), 'not');
        if (neg) eat();
        if (isKw(peek(), 'null')) eat();
        left = { type: 'isnull', expr: left, negate: neg };
      } else {
        break;
      }
    }
    return left;
  }
  function parseConcat() {
    let left = parseAdd();
    while (isOp(peek(), '&')) {
      eat();
      left = { type: 'bin', op: '&', left, right: parseAdd() };
    }
    return left;
  }
  function parseAdd() {
    let left = parseMod();
    while (isOp(peek(), '+') || isOp(peek(), '-')) {
      const op = eat().v;
      left = { type: 'bin', op, left, right: parseMod() };
    }
    return left;
  }
  function parseMod() {
    let left = parseMul();
    while (isKw(peek(), 'mod') || isOp(peek(), '\\')) {
      const tok = eat();
      left = { type: 'bin', op: tok.t === 'ident' ? 'mod' : '\\', left, right: parseMul() };
    }
    return left;
  }
  function parseMul() {
    let left = parseUnary();
    while (isOp(peek(), '*') || isOp(peek(), '/')) {
      const op = eat().v;
      left = { type: 'bin', op, left, right: parseUnary() };
    }
    return left;
  }
  function parseUnary() {
    if (isOp(peek(), '-')) {
      eat();
      return { type: 'un', op: '-', expr: parseUnary() };
    }
    if (isOp(peek(), '+')) {
      eat();
      return parseUnary();
    }
    return parsePostfix();
  }
  function parsePostfix() {
    let node = parsePrimary();
    while (peek()) {
      if (isOp(peek(), '!') || isOp(peek(), '.')) {
        const sep = eat().v;
        const member = peek();
        if (member && member.t === 'ident') {
          eat();
          node = { type: 'member', object: node, sep, name: member.v };
          continue;
        }
        break;
      }
      if (isOp(peek(), '(')) {
        eat();
        const args = [];
        if (!isOp(peek(), ')')) {
          while (true) {
            if (isOp(peek(), ',')) {
              args.push(null);
            } else {
              args.push(parseOr());
            }
            if (isOp(peek(), ',')) {
              eat();
              if (isOp(peek(), ')')) break;
            } else {
              break;
            }
          }
        }
        if (isOp(peek(), ')')) eat();
        node = { type: 'call', callee: node, args };
        continue;
      }
      break;
    }
    return node;
  }
  function parsePrimary() {
    const p = peek();
    if (!p) return { type: 'lit', v: null };
    if (p.t === 'num' || p.t === 'str') {
      eat();
      return { type: 'lit', v: p.v };
    }
    if (isOp(p, '(')) {
      eat();
      const expr = parseOr();
      if (isOp(peek(), ')')) eat();
      return expr;
    }
    if (p.t === 'ident') {
      eat();
      if (!p.bracketed) {
        const low = p.v.toLowerCase();
        if (low === 'true') return { type: 'lit', v: true };
        if (low === 'false') return { type: 'lit', v: false };
        if (low === 'null' || low === 'nothing') return { type: 'lit', v: null };
        if (low === 'empty') return { type: 'lit', v: '' };
        if (ACCESS_CONSTANTS.has(low)) return { type: 'lit', v: ACCESS_CONSTANTS.get(low) };
      }
      return { type: 'ident', name: p.v, bracketed: Boolean(p.bracketed) };
    }
    eat();
    return { type: 'lit', v: null };
  }

  return parseOr();
}

// ---------- VBA Source Preprocessor & Statement Parser ----------

function stripVbaComment(line) {
  let inStr = false;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (ch === '"') {
      if (inStr && line[i + 1] === '"') {
        i++;
        continue;
      }
      inStr = !inStr;
    } else if (!inStr && ch === "'") {
      return line.slice(0, i);
    }
  }
  return line;
}

function splitTopLevelColon(line) {
  const parts = [];
  let start = 0;
  let inStr = false;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (ch === '"') {
      if (inStr && line[i + 1] === '"') {
        i++;
        continue;
      }
      inStr = !inStr;
    } else if (!inStr && ch === ':') {
      parts.push(line.slice(start, i));
      start = i + 1;
    }
  }
  parts.push(line.slice(start));
  return parts;
}

function joinContinuations(source) {
  const lines = [];
  let buf = '';
  for (const raw of String(source ?? '').split(/\r?\n/)) {
    const noComment = stripVbaComment(raw);
    const trimmedEnd = noComment.trimEnd();
    if (trimmedEnd.endsWith(' _')) {
      buf += (buf ? ' ' : '') + trimmedEnd.slice(0, -2).trim();
    } else if (trimmedEnd === '_') {
      continue;
    } else if (buf) {
      lines.push(buf + ' ' + trimmedEnd.trim());
      buf = '';
    } else {
      lines.push(trimmedEnd);
    }
  }
  if (buf) lines.push(buf);
  return lines;
}

function parseVbaModule(moduleName, source) {
  const procs = new Map();
  const rawLines = joinContinuations(source);
  let i = 0;
  while (i < rawLines.length) {
    const line = rawLines[i].trim();
    const header = /^(?:(?:Private|Public|Friend)\s+)?(?:Static\s+)?(Sub|Function)\s+([A-Za-z_\u0080-\uffff][A-Za-z0-9_\u0080-\uffff]*)\s*\(([^)]*)\)/i.exec(line);
    if (!header) {
      i++;
      continue;
    }
    const kind = header[1].toLowerCase();
    const name = header[2];
    const params = header[3].trim()
      ? splitTopLevelArgs(header[3]).map(p => {
        const cleaned = p.trim()
          .replace(/^(?:Optional|ByVal|ByRef|ParamArray)\s+/i, '')
          .replace(/\s+As\s+.*$/i, '')
          .replace(/\s*=.*$/, '')
          .trim();
        return cleaned;
      }).filter(Boolean)
      : [];
    const body = [];
    const labels = new Map();
    i++;
    while (i < rawLines.length) {
      const inner = rawLines[i].trim();
      i++;
      if (/^End\s+(Sub|Function)$/i.test(inner)) break;
      if (!inner) continue;
      // Handle label:
      const labelMatch = /^([A-Za-z_\u0080-\uffff][A-Za-z0-9_\u0080-\uffff]*):(.*)$/.exec(inner);
      if (labelMatch) {
        labels.set(labelMatch[1].toLowerCase(), body.length);
        const rest = labelMatch[2].trim();
        if (rest) body.push(rest);
        continue;
      }
      if (/^Case\s+/i.test(inner)) {
        body.push(inner);
        continue;
      }
      const chunks = splitTopLevelColon(inner);
      for (const c of chunks) {
        const t = c.trim();
        if (t) body.push(t);
      }
    }
    procs.set(name.toLowerCase(), { moduleName, name, kind, params, body, labels });
  }
  return procs;
}

function findMatchingBlockEnd(body, startIdx) {
  let depth = 0;
  for (let i = startIdx + 1; i < body.length; i++) {
    const line = body[i];
    if (/^If\s+.*\s+Then\s*$/i.test(line)) depth++;
    else if (/^End\s+If$/i.test(line)) {
      if (depth === 0) return i;
      depth--;
    } else if (/^Select\s+Case\s+/i.test(line)) depth++;
    else if (/^End\s+Select$/i.test(line)) {
      if (depth === 0) return i;
      depth--;
    } else if (/^Do\b/i.test(line)) depth++;
    else if (/^Loop\b/i.test(line)) {
      if (depth === 0) return i;
      depth--;
    } else if (/^For\s+/i.test(line)) depth++;
    else if (/^Next\b/i.test(line)) {
      if (depth === 0) return i;
      depth--;
    }
  }
  return body.length - 1;
}

function splitIfBranches(body, startIdx, endIdx) {
  const branches = [];
  let depth = 0;
  let curCond = body[startIdx].replace(/^If\s+/i, '').replace(/\s+Then\s*$/i, '').trim();
  let curStart = startIdx + 1;
  for (let i = startIdx + 1; i < endIdx; i++) {
    const line = body[i];
    if (/^If\s+.*\s+Then\s*$/i.test(line)) depth++;
    else if (/^End\s+If$/i.test(line)) depth = Math.max(0, depth - 1);
    else if (depth === 0 && /^ElseIf\s+.*\s+Then\s*$/i.test(line)) {
      branches.push({ cond: curCond, start: curStart, end: i });
      curCond = line.replace(/^ElseIf\s+/i, '').replace(/\s+Then\s*$/i, '').trim();
      curStart = i + 1;
    } else if (depth === 0 && /^Else\s*$/i.test(line)) {
      branches.push({ cond: curCond, start: curStart, end: i });
      curCond = null;
      curStart = i + 1;
    }
  }
  branches.push({ cond: curCond, start: curStart, end: endIdx });
  return branches;
}

function findAssignmentOp(line) {
  let inStr = false;
  let depth = 0;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (ch === '"') {
      if (inStr && line[i + 1] === '"') {
        i++;
        continue;
      }
      inStr = !inStr;
    } else if (!inStr) {
      if (ch === '(') depth++;
      else if (ch === ')') depth = Math.max(0, depth - 1);
      else if (ch === '=' && depth === 0) {
        const prev = line[i - 1];
        const next = line[i + 1];
        if (prev !== '<' && prev !== '>' && prev !== '!' && next !== '=') {
          return i;
        }
      }
    }
  }
  return -1;
}

function matchSingleLineIf(line) {
  let inStr = false;
  let depth = 0;
  const low = line.toLowerCase();
  if (!low.startsWith('if ')) return null;
  for (let i = 3; i < line.length; i++) {
    const ch = line[i];
    if (ch === '"') {
      if (inStr && line[i + 1] === '"') {
        i++;
        continue;
      }
      inStr = !inStr;
    } else if (!inStr) {
      if (ch === '(') depth++;
      else if (ch === ')') depth = Math.max(0, depth - 1);
      else if (depth === 0 && /\sthen\s+/i.test(line.slice(i - 1, i + 6)) && line[i - 1] === ' ' && line.slice(i, i + 4).toLowerCase() === 'then' && /\s/.test(line[i + 4] ?? '')) {
        const cond = line.slice(3, i).trim();
        const rest = line.slice(i + 4).trim();
        if (!rest) return null;
        return { cond, rest };
      }
    }
  }
  return null;
}

// ---------- AccessRuntime ----------

export class AccessRuntime {
  constructor({ design, dbBridge, uiBridge = {}, vbaReadOnly = false }) {
    this.design = design ?? {};
    this.db = dbBridge;
    this.vbaReadOnly = Boolean(vbaReadOnly);
    this.ui = {
      onStateChange: uiBridge.onStateChange ?? (() => {}),
      onMessage: uiBridge.onMessage ?? (() => {}),
      onCopy: uiBridge.onCopy ?? (() => {}),
      onFocus: uiBridge.onFocus ?? (() => {}),
    };

    this.formsByName = new Map();
    this.queriesByName = new Map();
    this.macrosByName = new Map();
    this.standardProcs = new Map();
    this.formProcs = new Map();
    this.hasVbaModules = Array.isArray(this.design.vba_modules) && this.design.vba_modules.length > 0;
    this.lastVbaEngine = null;

    this.openForms = [];
    this.activeFormName = null;
    this.activeControlName = null;
    this.previousControlName = null;
    this.steps = 0;
    this.macroDepth = 0;
    this.callDepth = 0;
    this.messages = [];
    this.lastCopied = null;
    this.lastQuery = null;
    this.evaluatingControls = new Set();

    for (const f of this.design.forms ?? []) {
      if (f?.name && (f.object_type === 'Form' || !f.object_type)) {
        this.formsByName.set(looseIdent(f.name), f);
      }
    }
    this.knownFormNames = [...this.formsByName.values()].map(f => f.name);
    for (const q of this.design.queries ?? []) {
      if (q?.name) this.queriesByName.set(looseIdent(q.name), q);
    }
    for (const m of this.design.macros ?? []) {
      if (m?.name) this.macrosByName.set(looseIdent(m.name), m);
    }
    for (const mod of this.design.vba_modules ?? []) {
      const src = mod.source ?? mod.code ?? '';
      const procs = parseVbaModule(mod.name, src);
      if (mod.name?.startsWith('Form_')) {
        this.formProcs.set(looseIdent(mod.name.slice(5)), procs);
      } else {
        for (const [k, v] of procs) {
          this.standardProcs.set(k, v);
        }
      }
    }
  }

  setActiveControl(ctrlName) {
    if (ctrlName && this.activeControlName && looseIdent(this.activeControlName) !== looseIdent(ctrlName)) {
      this.previousControlName = this.activeControlName;
    }
    this.activeControlName = ctrlName ?? null;
  }

  snapshotFormsForVba() {
    const initial = new Map();
    const forms = this.openForms.map(inst => {
      const controlsObj = {};
      const initialCtrlMap = new Map();
      const seen = new Set();
      const addControl = (displayName, key) => {
        if (!displayName || seen.has(key)) return;
        seen.add(key);
        const def = this.getControlDef(inst, displayName);
        const style = inst.styles.get(key) ?? {};
        const layout = def?.layout ?? {};
        const val = this.getControlValue(inst, displayName);
        const entry = {
          name: displayName,
          value: toAccessScalar(val),
          caption: style.caption ?? (typeof layout.caption === 'string' ? layout.caption : null),
          font_name: style.fontName ?? (typeof layout.font_name === 'string' ? layout.font_name : null),
          font_size: style.fontSize ?? (typeof layout.font_size === 'number' ? layout.font_size : null),
          picture: style.picture ?? (typeof layout.picture === 'string' ? layout.picture : null),
          visible: style.visible ?? (layout.visible !== false),
          enabled: style.enabled ?? (layout.enabled !== false),
          locked: Boolean(layout.locked),
          fore_color: style.foreColor ?? (typeof layout.fore_color === 'number' ? layout.fore_color : null),
          back_color: style.backColor ?? (typeof layout.back_color === 'number' ? layout.back_color : null),
          tag: null,
        };
        controlsObj[displayName] = entry;
        initialCtrlMap.set(key, entry);
      };
      for (const c of inst.formDef.controls ?? []) {
        if (c?.name) addControl(c.name, looseIdent(c.name));
      }
      for (const key of inst.controls.keys()) {
        addControl(key, key);
      }
      for (const key of inst.styles.keys()) {
        addControl(key, key);
      }
      const row = inst.records[inst.recordIndex];
      if (row) {
        for (const col of Object.keys(row)) {
          addControl(col, looseIdent(col));
        }
      }
      initial.set(looseIdent(inst.name), initialCtrlMap);
      return {
        name: inst.name,
        caption: inst.formDef.layout?.caption ?? inst.name,
        record_source: inst.formDef.layout?.record_source ?? '',
        filter: inst.whereCondition ?? '',
        filter_on: Boolean(inst.whereCondition),
        visible: true,
        controls: controlsObj,
      };
    });
    return { forms, initial };
  }

  async applyVbaResult(res, contextForm, initialSnapshot) {
    for (const fState of res.forms ?? []) {
      const inst = this.getFormInstance(fState.name);
      if (!inst) continue;
      const initCtrls = initialSnapshot.get(looseIdent(inst.name)) ?? new Map();
      for (const [ctrlKey, ctrlState] of Object.entries(fState.controls ?? {})) {
        const name = ctrlState?.name || ctrlKey;
        const low = looseIdent(name);
        const before = initCtrls.get(low);
        const nextVal = fromAccessScalar(ctrlState?.value);
        const prevVal = before ? fromAccessScalar(before.value) : undefined;
        if (!before || nextVal !== prevVal) {
          this.setControlValue(inst, name, nextVal);
        }
        const stylePairs = [
          ['font_name', 'fontName'],
          ['font_size', 'fontSize'],
          ['picture', 'picture'],
          ['caption', 'caption'],
          ['visible', 'visible'],
          ['enabled', 'enabled'],
          ['fore_color', 'foreColor'],
          ['back_color', 'backColor'],
        ];
        for (const [jsonProp, jsProp] of stylePairs) {
          const nextP = ctrlState?.[jsonProp];
          const prevP = before?.[jsonProp];
          if (nextP !== prevP && (before || (nextP !== null && nextP !== undefined))) {
            this.setControlProp(inst, name, jsProp, nextP);
          }
        }
      }
    }

    if (res.active_control) {
      this.setActiveControl(res.active_control);
      this.ui.onFocus(res.active_form ?? contextForm?.name ?? null, res.active_control);
    }
    for (const msg of res.messages ?? []) {
      this.notifyMessage(msg);
    }
    if (res.clipboard_text !== null && res.clipboard_text !== undefined) {
      this.lastCopied = res.clipboard_text;
      await this.ui.onCopy(res.clipboard_text);
    }
    for (const act of res.actions ?? []) {
      const action = String(act?.action ?? '').toLowerCase();
      const args = Array.isArray(act?.args) ? act.args : [];
      if (action === 'runmacro' && args[0]) {
        await this.runMacro(args[0], this.getActiveForm() ?? contextForm);
      } else if (action === 'openform' && args[0]) {
        await this.openForm(args[0], { whereCondition: args[3] || undefined });
      } else if (action === 'close') {
        await this.closeForm(args[1] || undefined);
      } else if (action === 'openquery' && args[0]) {
        const q = this.queriesByName.get(looseIdent(args[0]));
        if (q) {
          const sql = normalizeAccessSql(q.sqlite_parameterized_sql || q.sqlite_sql || q.sql || '');
          const qRes = await this.db.execSql(sql, []);
          this.lastQuery = { name: q.name, ...qRes };
          this.notifyMessage(`クエリ「${q.name}」を実行しました（${qRes.rows?.length ?? qRes.changes ?? 0}件）。`);
        }
      } else if (action === 'gotorecord') {
        await this.gotoRecord(this.getActiveForm() ?? contextForm, args[2] || 'next');
      } else if (action === 'gotocontrol' && args[0]) {
        const ctrl = String(args[0]).replace(/^\[|\]$/g, '');
        this.setActiveControl(ctrl);
        this.ui.onFocus(this.getActiveForm()?.name ?? null, ctrl);
      }
    }
  }

  async tryRunVbaWasm(procName, args, activeForm) {
    if (!this.hasVbaModules || typeof this.db?.runVba !== 'function') {
      return { handled: false, value: null };
    }
    const { forms, initial } = this.snapshotFormsForVba();
    const req = {
      proc_name: procName,
      args: (args ?? []).map(toAccessScalar),
      read_only: this.vbaReadOnly,
      forms,
      active_form: activeForm?.name ?? this.activeFormName,
      active_control: this.activeControlName,
      previous_control: this.previousControlName,
    };
    const res = await this.db.runVba(req);
    if (!res || res.fallback) {
      return { handled: false, value: null };
    }
    this.lastVbaEngine = 'wasm';
    await this.applyVbaResult(res, activeForm, initial);
    return { handled: true, value: fromAccessScalar(res.value) };
  }

  getActiveForm() {
    if (this.activeFormName) {
      const found = this.openForms.find(f => looseIdent(f.name) === looseIdent(this.activeFormName));
      if (found) return found;
    }
    return this.openForms.at(-1) ?? null;
  }

  getFormInstance(formName) {
    return this.openForms.find(f => looseIdent(f.name) === looseIdent(formName)) ?? null;
  }

  getControlDef(formInst, ctrlName) {
    const target = looseIdent(ctrlName);
    return (formInst.formDef.controls ?? []).find(c => looseIdent(c.name) === target)
      ?? (formInst.formDef.controls ?? []).find(c => looseIdent(c.layout?.control_source) === target)
      ?? null;
  }

  evalSyncBuiltin(name, args) {
    const low = name.toLowerCase();
    switch (low) {
      case 'nz': return nz(args[0], args.length > 1 ? args[1] : '');
      case 'iif': return vbaTruthy(args[0]) ? args[1] : (args[2] ?? null);
      case 'isnull': return args[0] === null || args[0] === undefined;
      case 'len': return toStr(args[0]).length;
      case 'mid': {
        const s = toStr(args[0]);
        const start = Math.max(0, Math.trunc(toNum(args[1])) - 1);
        return args.length > 2 ? s.slice(start, start + Math.max(0, Math.trunc(toNum(args[2])))) : s.slice(start);
      }
      case 'left': return toStr(args[0]).slice(0, Math.max(0, Math.trunc(toNum(args[1]))));
      case 'right': {
        const s = toStr(args[0]);
        const n = Math.max(0, Math.trunc(toNum(args[1])));
        return n === 0 ? '' : s.slice(-n);
      }
      case 'trim': return toStr(args[0]).trim();
      case 'ltrim': return toStr(args[0]).trimStart();
      case 'rtrim': return toStr(args[0]).trimEnd();
      case 'ucase': return toStr(args[0]).toUpperCase();
      case 'lcase': return toStr(args[0]).toLowerCase();
      case 'instr': {
        if (args.length >= 3 && typeof args[0] === 'number') {
          const idx = toStr(args[1]).toLowerCase().indexOf(toStr(args[2]).toLowerCase(), Math.max(0, args[0] - 1));
          return idx === -1 ? 0 : idx + 1;
        }
        const idx = toStr(args[0]).toLowerCase().indexOf(toStr(args[1]).toLowerCase());
        return idx === -1 ? 0 : idx + 1;
      }
      case 'replace': return toStr(args[0]).replaceAll(toStr(args[1]), toStr(args[2] ?? ''));
      case 'chrw':
      case 'chr': return String.fromCodePoint(Math.max(0, Math.trunc(toNum(args[0]))));
      case 'ascw':
      case 'asc': return toStr(args[0]).codePointAt(0) ?? 0;
      case 'hex': return Math.trunc(toNum(args[0])).toString(16).toUpperCase();
      case 'clng':
      case 'cint':
      case 'int': return Math.trunc(toNum(args[0]));
      case 'cdbl':
      case 'val': return toNum(args[0]);
      case 'cstr': return toStr(args[0]);
      default: return null;
    }
  }

  evalSyncAst(node, formInst) {
    if (!node) return null;
    if (node.type === 'lit') return node.v;
    if (node.type === 'isnull') {
      const v = this.evalSyncAst(node.expr, formInst);
      const isN = v === null || v === undefined;
      return node.negate ? !isN : isN;
    }
    if (node.type === 'un') {
      const v = this.evalSyncAst(node.expr, formInst);
      if (node.op === '-') return -toNum(v);
      if (node.op === 'not') return !vbaTruthy(v);
      return v;
    }
    if (node.type === 'bin') {
      const op = node.op;
      if (op === 'and') {
        return vbaTruthy(this.evalSyncAst(node.left, formInst)) && vbaTruthy(this.evalSyncAst(node.right, formInst));
      }
      if (op === 'or') {
        return vbaTruthy(this.evalSyncAst(node.left, formInst)) || vbaTruthy(this.evalSyncAst(node.right, formInst));
      }
      const l = this.evalSyncAst(node.left, formInst);
      const r = this.evalSyncAst(node.right, formInst);
      switch (op) {
        case '&': return toStr(l) + toStr(r);
        case '+':
          if (typeof l === 'string' || typeof r === 'string') return toStr(l) + toStr(r);
          return toNum(l) + toNum(r);
        case '-': return toNum(l) - toNum(r);
        case '*': return toNum(l) * toNum(r);
        case '/': return toNum(r) === 0 ? 0 : toNum(l) / toNum(r);
        case '\\': return toNum(r) === 0 ? 0 : Math.trunc(toNum(l) / toNum(r));
        case 'mod': return toNum(r) === 0 ? 0 : Math.trunc(toNum(l)) % Math.trunc(toNum(r));
        case '=': return vbaEq(l, r);
        case '<>': return !vbaEq(l, r);
        case '<': return vbaCmp(l, r) < 0;
        case '<=': return vbaCmp(l, r) <= 0;
        case '>': return vbaCmp(l, r) > 0;
        case '>=': return vbaCmp(l, r) >= 0;
        case 'like': return evaluateAccessLike(l, r);
        default: return null;
      }
    }
    if (node.type === 'ident' || node.type === 'member') {
      const ref = this.resolveRef(node, formInst, null);
      return this.unwrapValue(this.readRef(ref));
    }
    if (node.type === 'call' && node.callee.type === 'ident') {
      const low = node.callee.name.toLowerCase();
      if (low === 'iif') {
        const cond = this.evalSyncAst(node.args[0], formInst);
        return vbaTruthy(cond)
          ? (node.args[1] ? this.evalSyncAst(node.args[1], formInst) : null)
          : (node.args[2] ? this.evalSyncAst(node.args[2], formInst) : null);
      }
      const vals = node.args.map(a => a ? this.evalSyncAst(a, formInst) : null);
      return this.evalSyncBuiltin(node.callee.name, vals);
    }
    return null;
  }

  getControlValue(formInst, ctrlName) {
    if (!formInst) return null;
    const key = looseIdent(ctrlName);
    if (formInst.controls.has(key)) {
      return formInst.controls.get(key);
    }
    const def = this.getControlDef(formInst, ctrlName);
    if (def) {
      const defKey = looseIdent(def.name);
      if (formInst.controls.has(defKey)) return formInst.controls.get(defKey);
      const cs = def.layout?.control_source;
      if (cs && cs.startsWith('=')) {
        const guardKey = `${looseIdent(formInst.name)}!${defKey}`;
        if (!this.evaluatingControls.has(guardKey)) {
          this.evaluatingControls.add(guardKey);
          try {
            const ast = parseExpr(cs.slice(1), { singleQuoteString: true });
            return this.evalSyncAst(ast, formInst);
          } catch {
            return null;
          } finally {
            this.evaluatingControls.delete(guardKey);
          }
        }
        return null;
      }
      if (cs) {
        const row = formInst.records[formInst.recordIndex];
        if (row) {
          const rk = Object.keys(row).find(k => looseIdent(k) === looseIdent(cs));
          if (rk !== undefined) return row[rk];
        }
      }
      if (def.layout?.default_value !== undefined && def.layout?.default_value !== null) {
        const dv = String(def.layout.default_value).trim();
        if (dv.startsWith('"') && dv.endsWith('"')) return dv.slice(1, -1);
        return dv;
      }
    }
    // Fall back to direct column lookup on the current bound record
    const row = formInst.records[formInst.recordIndex];
    if (row) {
      const rk = Object.keys(row).find(k => looseIdent(k) === key);
      if (rk !== undefined) return row[rk];
    }
    return null;
  }

  setControlValue(formInst, ctrlName, value) {
    if (!formInst) return;
    const key = looseIdent(ctrlName);
    formInst.controls.set(key, value ?? null);
    const def = this.getControlDef(formInst, ctrlName);
    if (def) {
      formInst.controls.set(looseIdent(def.name), value ?? null);
    }
  }

  setControlProp(formInst, ctrlName, prop, value) {
    if (!formInst) return;
    const key = looseIdent(ctrlName);
    let style = formInst.styles.get(key);
    if (!style) {
      style = {};
      formInst.styles.set(key, style);
    }
    const p = prop.toLowerCase();
    if (p === 'fontname') style.fontName = value == null ? null : String(value);
    else if (p === 'fontsize') style.fontSize = Number(value) || null;
    else if (p === 'visible') style.visible = vbaTruthy(value);
    else if (p === 'forecolor') style.foreColor = value;
    else if (p === 'backcolor') style.backColor = value;
    else if (p === 'picture') style.picture = value == null ? null : String(value);
    else if (p === 'caption') style.caption = value == null ? null : String(value);
    else if (p === 'enabled') style.enabled = vbaTruthy(value);
    else if (p === 'value') this.setControlValue(formInst, ctrlName, value);
  }

  resetBudget() {
    this.steps = 0;
  }

  tick() {
    if (++this.steps > MAX_STEPS) {
      throw new Error('実行ステップ数の上限を超えました。');
    }
  }

  notifyMessage(text) {
    const msg = toStr(text);
    this.messages.push(msg);
    this.ui.onMessage(msg);
  }

  async openForm(rawName, options = {}) {
    const name = repairCp932FormName(rawName, this.knownFormNames);
    const formDef = this.formsByName.get(looseIdent(name));
    if (!formDef) {
      this.notifyMessage(`フォーム「${name}」が見つかりません。`);
      return null;
    }
    let inst = this.getFormInstance(formDef.name);
    if (!inst) {
      inst = {
        name: formDef.name,
        formDef,
        controls: new Map(),
        styles: new Map(),
        columns: [],
        records: [],
        totalRecords: 0,
        recordIndex: 0,
        whereCondition: null,
        dataMode: options.dataMode ?? null,
      };
      this.openForms.push(inst);
    } else if (options.whereCondition !== undefined) {
      inst.controls.clear();
    }
    inst.whereCondition = options.whereCondition ?? null;
    this.activeFormName = inst.name;

    await this.loadFormRecords(inst);
    await this.fireFormEvent(inst, 'Open');
    await this.fireFormEvent(inst, 'Load');
    await this.fireFormEvent(inst, 'Current');
    this.ui.onStateChange();
    return inst;
  }

  async closeForm(formName) {
    const target = formName
      ? this.getFormInstance(formName)
      : this.getActiveForm();
    if (!target) return;
    this.openForms = this.openForms.filter(f => f !== target);
    if (this.activeFormName && looseIdent(this.activeFormName) === looseIdent(target.name)) {
      this.activeFormName = this.openForms.at(-1)?.name ?? null;
    }
    this.ui.onStateChange();
  }

  async gotoRecord(formInst, action) {
    if (!formInst || !formInst.records.length) return;
    const low = String(action).toLowerCase();
    if (low === 'first' || low === '2') formInst.recordIndex = 0;
    else if (low === 'last' || low === '3') formInst.recordIndex = formInst.records.length - 1;
    else if (low === 'prev' || low === 'previous' || low === '0') formInst.recordIndex = Math.max(0, formInst.recordIndex - 1);
    else if (low === 'next' || low === '1') formInst.recordIndex = Math.min(formInst.records.length - 1, formInst.recordIndex + 1);
    else if (typeof action === 'number') formInst.recordIndex = Math.max(0, Math.min(formInst.records.length - 1, action));
    formInst.controls.clear();
    await this.fireFormEvent(formInst, 'Current');
    this.ui.onStateChange();
  }

  buildWhereFromCondition(condStr, activeForm) {
    if (!condStr || !String(condStr).trim()) return { sql: '', params: [] };
    const params = [];
    const replaced = String(condStr).replace(/\[?Forms\]?!\[?([^\]!]+)\]?!\[?([^\]!\s=<>(),]+)\]?/gi, (_, fName, cName) => {
      const f = this.getFormInstance(fName);
      params.push(f ? this.getControlValue(f, cName) : null);
      return '?';
    });
    return { sql: normalizeAccessSql(replaced), params };
  }

  async loadFormRecords(inst) {
    const recSrc = inst.formDef.layout?.record_source
      ?? inst.formDef.named_properties?.RecordSource
      ?? '';
    if (!recSrc || !String(recSrc).trim()) {
      inst.columns = [];
      inst.records = [];
      inst.totalRecords = 0;
      inst.recordIndex = 0;
      return;
    }
    const where = this.buildWhereFromCondition(inst.whereCondition, inst);
    const queryDef = this.queriesByName.get(looseIdent(recSrc));
    if (queryDef && Array.isArray(queryDef.parameters) && queryDef.parameters.some(p => p.jet_type === 'FormControl' || /^forms!/i.test(p.name))) {
      const baseSql = (queryDef.sqlite_parameterized_sql || queryDef.sqlite_sql || normalizeAccessSql(queryDef.sql || ''))
        .replace(/;\s*$/, '');
      const boundParams = [];
      const isLikeQuery = /\blike\s+\?/i.test(baseSql);
      for (const p of queryDef.parameters) {
        const m = /^forms!([^!]+)!(.+)$/i.exec(p.name || '');
        if (m) {
          const srcForm = this.getFormInstance(m[1]);
          const val = srcForm ? this.getControlValue(srcForm, m[2]) : null;
          boundParams.push(val ?? (isLikeQuery ? '' : null));
        } else {
          boundParams.push(isLikeQuery ? '' : null);
        }
      }
      const sql = where.sql
        ? `SELECT * FROM (${baseSql}) AS _q WHERE ${where.sql} LIMIT 200`
        : `${baseSql} LIMIT 200`;
      const res = await this.db.execSql(sql, [...boundParams, ...where.params]);
      inst.columns = res.columns ?? [];
      inst.records = (res.rows ?? []).map(r => Object.fromEntries(inst.columns.map((c, i) => [c, r[i]])));
      inst.totalRecords = inst.records.length;
      inst.recordIndex = 0;
      return;
    }
    const res = await this.db.queryRecords(recSrc, where.sql, where.params, 200, 0);
    inst.columns = res.columns ?? [];
    inst.records = (res.rows ?? []).map(r => Array.isArray(r) ? Object.fromEntries(inst.columns.map((c, i) => [c, r[i]])) : r);
    inst.totalRecords = res.total ?? inst.records.length;
    inst.recordIndex = 0;
  }

  async fireFormEvent(inst, eventName) {
    const key = `On${eventName}`;
    const propVal = inst.formDef.layout?.events?.[key]
      ?? inst.formDef.named_properties?.[key];
    if (!propVal) return;
    if (propVal === '[Event Procedure]') {
      const qualified = `Form_${inst.name}.Form_${eventName}`;
      const wasm = await this.tryRunVbaWasm(qualified, [], inst);
      if (wasm.handled) return;
      const procs = this.formProcs.get(looseIdent(inst.name));
      const proc = procs?.get(`form_${eventName.toLowerCase()}`);
      if (proc) {
        this.lastVbaEngine = 'js';
        await this.execProc(proc, [], inst);
      }
    } else {
      await this.runMacro(propVal, inst);
    }
  }

  async fireControlEvent(formName, ctrlName, eventName = 'OnClick') {
    this.resetBudget();
    const inst = this.getFormInstance(formName) ?? this.getActiveForm();
    if (!inst) return;
    this.activeFormName = inst.name;
    this.setActiveControl(ctrlName);
    const def = this.getControlDef(inst, ctrlName);
    const propVal = def?.layout?.events?.[eventName]
      ?? def?.named_properties?.[eventName];
    if (!propVal) return;
    const suffix = eventName.startsWith('On') ? eventName.slice(2) : eventName;
    if (propVal === '[Event Procedure]') {
      const qualified = `Form_${inst.name}.${ctrlName}_${suffix}`;
      const wasm = await this.tryRunVbaWasm(qualified, [], inst);
      if (wasm.handled) {
        this.ui.onStateChange();
        return;
      }
      const procs = this.formProcs.get(looseIdent(inst.name));
      const proc = procs?.get(`${ctrlName}_${suffix}`.toLowerCase());
      if (proc) {
        this.lastVbaEngine = 'js';
        await this.execProc(proc, [], inst);
      } else {
        this.notifyMessage(`イベントプロシージャ ${ctrlName}_${suffix} が見つかりません。`);
      }
    } else {
      await this.runMacro(propVal, inst);
    }
    this.ui.onStateChange();
  }

  async runMacro(name, activeForm = null) {
    if (this.macroDepth >= MAX_MACRO_DEPTH) {
      throw new Error('マクロの呼び出し階層が上限を超えました。');
    }
    const def = this.macrosByName.get(looseIdent(name));
    if (!def) {
      this.notifyMessage(`マクロ「${name}」が見つかりません。`);
      return;
    }
    this.macroDepth++;
    try {
      await this.execMacroStatements(def.statements ?? [], activeForm ?? this.getActiveForm());
    } finally {
      this.macroDepth--;
    }
  }

  async execMacroStatements(stmts, activeForm) {
    for (const st of stmts) {
      this.tick();
      if (st.type === 'conditional') {
        for (const br of st.branches ?? []) {
          const ok = !br.condition || vbaTruthy(await this.evalExprString(br.condition, activeForm, null, { singleQuoteString: true }));
          if (ok) {
            await this.execMacroStatements(br.statements ?? [], activeForm);
            break;
          }
        }
        continue;
      }
      if (st.type === 'group' || st.type === 'sub_macro' || st.type === 'data_block') {
        await this.execMacroStatements(st.statements ?? [], activeForm);
        continue;
      }
      if (st.type !== 'action') continue;
      const args = st.arguments ?? {};
      const action = String(st.name ?? '').toLowerCase();
      if (action === 'openform') {
        await this.openForm(args.FormName, { whereCondition: args.WhereCondition, dataMode: args.DataMode, view: args.View });
      } else if (action === 'closewindow') {
        await this.closeForm(args.ObjectName);
      } else if (action === 'setvalue') {
        const val = await this.evalExprString(args.Expression ?? '', this.getActiveForm() ?? activeForm, null, { singleQuoteString: true });
        await this.assignTarget(args.Item ?? '', val, this.getActiveForm() ?? activeForm, null);
      } else if (action === 'runcode') {
        const fnExpr = String(args.FunctionName ?? '').trim();
        if (fnExpr) await this.evalExprString(fnExpr, this.getActiveForm() ?? activeForm, null, { singleQuoteString: true });
      } else if (action === 'runmacro') {
        await this.runMacro(args.MacroName, this.getActiveForm() ?? activeForm);
      } else if (action === 'openquery') {
        const q = this.queriesByName.get(looseIdent(args.QueryName));
        if (q) {
          const sql = normalizeAccessSql(q.sqlite_parameterized_sql || q.sqlite_sql || q.sql || '');
          const res = await this.db.execSql(sql, []);
          this.lastQuery = { name: q.name, ...res };
          this.notifyMessage(`クエリ「${q.name}」を実行しました（${res.rows?.length ?? res.changes ?? 0}件）。`);
        } else {
          this.notifyMessage(`クエリ「${args.QueryName}」が見つかりません。`);
        }
      } else if (action === 'gotocontrol') {
        const ctrl = String(args.ControlName ?? '').replace(/^\[|\]$/g, '');
        this.activeControlName = ctrl;
        this.ui.onFocus(this.getActiveForm()?.name ?? null, ctrl);
      } else if (action === 'gotorecord') {
        await this.gotoRecord(this.getActiveForm() ?? activeForm, args.Record ?? 'Next');
      } else if (action === 'messagebox') {
        this.notifyMessage(args.Message ?? '');
      } else if (action === 'repaintobject') {
        this.ui.onStateChange();
      } else if (action === 'stopmacro' || action === 'stopallmacros') {
        return;
      }
    }
  }

  async evalExprString(exprStr, activeForm, scope, opts = {}) {
    if (exprStr === null || exprStr === undefined || String(exprStr).trim() === '') return '';
    const ast = parseExpr(String(exprStr), opts);
    return this.evalAst(ast, activeForm, scope);
  }

  resolveRef(node, activeForm, scope) {
    if (node.type === 'ident') {
      const low = node.name.toLowerCase();
      if (low === 'me') return { kind: 'form', form: activeForm };
      if (low === 'forms') return { kind: 'forms' };
      if (low === 'currentproject') return { kind: 'currentproject' };
      if (low === 'screen') return { kind: 'screen' };
      if (scope && scope.has(low)) return { kind: 'var', name: low, value: scope.get(low) };
      if (activeForm && this.getControlDef(activeForm, node.name)) {
        return { kind: 'control', form: activeForm, name: node.name };
      }
      const row = activeForm?.records?.[activeForm.recordIndex];
      if (row && Object.keys(row).some(k => looseIdent(k) === low)) {
        return { kind: 'control', form: activeForm, name: node.name };
      }
      return { kind: 'var', name: low, value: scope?.get(low) ?? null };
    }
    if (node.type === 'member') {
      const base = this.resolveRef(node.object, activeForm, scope);
      if (base.kind === 'forms') {
        return { kind: 'form', form: this.getFormInstance(node.name), formName: node.name };
      }
      if (base.kind === 'form') {
        return { kind: 'control', form: base.form, name: node.name };
      }
      if (base.kind === 'control') {
        return { kind: 'control_prop', form: base.form, ctrl: base.name, prop: node.name };
      }
      if (base.kind === 'currentproject' && node.name.toLowerCase() === 'connection') {
        return { kind: 'lit', value: { __type: 'connection' } };
      }
      if (base.kind === 'screen' && node.name.toLowerCase() === 'previouscontrol') {
        return { kind: 'control', form: this.getActiveForm(), name: this.activeControlName };
      }
      const obj = base.kind === 'field' ? this.readRef(base) : base.value;
      if (obj && typeof obj === 'object') {
        if (obj.__type === 'recordset') {
          if (node.sep === '!') {
            return { kind: 'field', rs: obj, name: node.name };
          }
          const low = node.name.toLowerCase();
          if (low === 'eof') return { kind: 'lit', value: obj.index >= obj.rows.length };
          if (low === 'bof') return { kind: 'lit', value: obj.rows.length === 0 || obj.index < 0 };
        }
        if (obj.__type === 'field') {
          if (node.name.toLowerCase() === 'value') return { kind: 'lit', value: obj.value };
        }
        if (obj.__type === 'command') {
          return { kind: 'obj_prop', obj, prop: node.name };
        }
      }
      return { kind: 'lit', value: null };
    }
    return null;
  }

  readRef(ref) {
    if (!ref) return null;
    if (ref.kind === 'lit') return ref.value;
    if (ref.kind === 'var') return ref.value;
    if (ref.kind === 'control') return ref.form ? this.getControlValue(ref.form, ref.name) : null;
    if (ref.kind === 'control_prop') {
      if (!ref.form) return null;
      const p = ref.prop.toLowerCase();
      if (p === 'value') return this.getControlValue(ref.form, ref.ctrl);
      const override = ref.form.styles.get(looseIdent(ref.ctrl));
      if (p === 'fontname') return override?.fontName ?? this.getControlDef(ref.form, ref.ctrl)?.layout?.font_name ?? null;
      if (p === 'visible') return override?.visible ?? this.getControlDef(ref.form, ref.ctrl)?.layout?.visible ?? true;
      if (p === 'picture') return override?.picture ?? null;
      return null;
    }
    if (ref.kind === 'field') {
      const row = ref.rs.rows[ref.rs.index];
      if (!row) return { __type: 'field', value: null };
      const k = Object.keys(row).find(col => looseIdent(col) === looseIdent(ref.name));
      return { __type: 'field', value: k !== undefined ? row[k] : null };
    }
    if (ref.kind === 'obj_prop') {
      const k = Object.keys(ref.obj).find(key => key.toLowerCase() === ref.prop.toLowerCase());
      return k ? ref.obj[k] : null;
    }
    return null;
  }

  unwrapValue(val) {
    if (val && typeof val === 'object' && val.__type === 'field') return val.value;
    return val;
  }

  async evalAst(node, activeForm, scope) {
    this.tick();
    if (!node) return null;
    if (node.type === 'lit') return node.v;
    if (node.type === 'isnull') {
      const v = this.unwrapValue(await this.evalAst(node.expr, activeForm, scope));
      const isN = v === null || v === undefined;
      return node.negate ? !isN : isN;
    }
    if (node.type === 'un') {
      const v = this.unwrapValue(await this.evalAst(node.expr, activeForm, scope));
      if (node.op === '-') return -toNum(v);
      if (node.op === 'not') return !vbaTruthy(v);
      return v;
    }
    if (node.type === 'bin') {
      const op = node.op;
      if (op === 'and') {
        const l = this.unwrapValue(await this.evalAst(node.left, activeForm, scope));
        return vbaTruthy(l) && vbaTruthy(this.unwrapValue(await this.evalAst(node.right, activeForm, scope)));
      }
      if (op === 'or') {
        const l = this.unwrapValue(await this.evalAst(node.left, activeForm, scope));
        return vbaTruthy(l) || vbaTruthy(this.unwrapValue(await this.evalAst(node.right, activeForm, scope)));
      }
      const l = this.unwrapValue(await this.evalAst(node.left, activeForm, scope));
      const r = this.unwrapValue(await this.evalAst(node.right, activeForm, scope));
      switch (op) {
        case '&': return toStr(l) + toStr(r);
        case '+':
          if (typeof l === 'string' || typeof r === 'string') return toStr(l) + toStr(r);
          return toNum(l) + toNum(r);
        case '-': return toNum(l) - toNum(r);
        case '*': return toNum(l) * toNum(r);
        case '/': return toNum(r) === 0 ? 0 : toNum(l) / toNum(r);
        case '\\': return toNum(r) === 0 ? 0 : Math.trunc(toNum(l) / toNum(r));
        case 'mod': return toNum(r) === 0 ? 0 : Math.trunc(toNum(l)) % Math.trunc(toNum(r));
        case '=': return vbaEq(l, r);
        case '<>': return !vbaEq(l, r);
        case '<': return vbaCmp(l, r) < 0;
        case '<=': return vbaCmp(l, r) <= 0;
        case '>': return vbaCmp(l, r) > 0;
        case '>=': return vbaCmp(l, r) >= 0;
        case 'like': return evaluateAccessLike(l, r);
        default: return null;
      }
    }
    if (node.type === 'ident' || node.type === 'member') {
      const ref = this.resolveRef(node, activeForm, scope);
      return this.unwrapValue(this.readRef(ref));
    }
    if (node.type === 'call') {
      const argVals = [];
      for (const a of node.args) {
        argVals.push(a ? this.unwrapValue(await this.evalAst(a, activeForm, scope)) : null);
      }
      if (node.callee.type === 'ident') {
        const fnLow = node.callee.name.toLowerCase();
        // Check array variable access
        if (scope?.has(fnLow) && Array.isArray(scope.get(fnLow))) {
          return scope.get(fnLow)[Math.trunc(toNum(argVals[0]))] ?? null;
        }
        return this.callFunction(node.callee.name, argVals, activeForm);
      }
      if (node.callee.type === 'member') {
        const obj = this.readRef(this.resolveRef(node.callee.object, activeForm, scope));
        if (obj && typeof obj === 'object' && obj.__type === 'recordset') {
          const row = obj.rows[obj.index];
          if (!row) return null;
          const k = Object.keys(row).find(col => looseIdent(col) === looseIdent(argVals[0]));
          return k !== undefined ? row[k] : null;
        }
      }
      return null;
    }
    return null;
  }

  async callFunction(name, args, activeForm) {
    const low = name.toLowerCase();
    switch (low) {
      case 'nz': return nz(args[0], args.length > 1 ? args[1] : '');
      case 'iif': return vbaTruthy(args[0]) ? args[1] : (args[2] ?? null);
      case 'isnull': return args[0] === null || args[0] === undefined;
      case 'len': return toStr(args[0]).length;
      case 'mid': {
        const s = toStr(args[0]);
        const start = Math.max(0, Math.trunc(toNum(args[1])) - 1);
        return args.length > 2 ? s.slice(start, start + Math.max(0, Math.trunc(toNum(args[2])))) : s.slice(start);
      }
      case 'left': return toStr(args[0]).slice(0, Math.max(0, Math.trunc(toNum(args[1]))));
      case 'right': {
        const s = toStr(args[0]);
        const n = Math.max(0, Math.trunc(toNum(args[1])));
        return n === 0 ? '' : s.slice(-n);
      }
      case 'trim': return toStr(args[0]).trim();
      case 'ltrim': return toStr(args[0]).trimStart();
      case 'rtrim': return toStr(args[0]).trimEnd();
      case 'ucase': return toStr(args[0]).toUpperCase();
      case 'lcase': return toStr(args[0]).toLowerCase();
      case 'instr': {
        if (args.length >= 3 && typeof args[0] === 'number') {
          const idx = toStr(args[1]).toLowerCase().indexOf(toStr(args[2]).toLowerCase(), Math.max(0, args[0] - 1));
          return idx === -1 ? 0 : idx + 1;
        }
        const idx = toStr(args[0]).toLowerCase().indexOf(toStr(args[1]).toLowerCase());
        return idx === -1 ? 0 : idx + 1;
      }
      case 'replace': return toStr(args[0]).replaceAll(toStr(args[1]), toStr(args[2] ?? ''));
      case 'chrw':
      case 'chr': return String.fromCodePoint(Math.max(0, Math.trunc(toNum(args[0]))));
      case 'ascw':
      case 'asc': return toStr(args[0]).codePointAt(0) ?? 0;
      case 'hex': return Math.trunc(toNum(args[0])).toString(16).toUpperCase();
      case 'clng':
      case 'cint':
      case 'int': return Math.trunc(toNum(args[0]));
      case 'cdbl':
      case 'val': return toNum(args[0]);
      case 'cstr': return toStr(args[0]);
      case 'date': return new Date().toISOString().slice(0, 10);
      case 'now': return new Date().toISOString().replace('T', ' ').slice(0, 19);
      case 'weekday': {
        const d = args[0] ? new Date(args[0]) : new Date();
        return Number.isNaN(d.getTime()) ? 1 : d.getDay() + 1;
      }
      case 'syscmd': return '9.0';
      case 'ubound': return Array.isArray(args[0]) ? args[0].length - 1 : -1;
      case 'lbound': return 0;
      case 'msgbox':
        this.notifyMessage(args[0]);
        return 1;
      case 'dlookup':
        return this.db.dlookup(toStr(args[0]), toStr(args[1]), args[2] ? toStr(args[2]) : '');
      case 'dcount':
        return this.db.dcount(toStr(args[0]), toStr(args[1]), args[2] ? toStr(args[2]) : '');
      default: break;
    }
    const formProc = activeForm && this.formProcs.get(looseIdent(activeForm.name))?.get(low);
    const qualified = formProc ? `Form_${activeForm.name}.${name}` : name;
    const wasm = await this.tryRunVbaWasm(qualified, args, activeForm);
    if (wasm.handled) {
      return wasm.value;
    }
    const proc = formProc ?? this.standardProcs.get(low);
    if (proc) {
      this.lastVbaEngine = 'js';
      return this.execProc(proc, args, activeForm);
    }
    return null;
  }

  async assignTarget(lhsStr, val, activeForm, scope) {
    const ast = parseExpr(lhsStr);
    if (ast.type === 'ident') {
      const low = ast.name.toLowerCase();
      if (scope) scope.set(low, val);
      return;
    }
    if (ast.type === 'member') {
      const ref = this.resolveRef(ast, activeForm, scope);
      if (ref?.kind === 'control') {
        this.setControlValue(ref.form, ref.name, val);
      } else if (ref?.kind === 'control_prop') {
        this.setControlProp(ref.form, ref.ctrl, ref.prop, val);
      } else if (ref?.kind === 'obj_prop') {
        ref.obj[ref.prop.toLowerCase()] = val;
        ref.obj[ref.prop] = val;
      }
    }
  }

  async execProc(proc, argValues, activeForm) {
    if (this.callDepth >= MAX_CALL_DEPTH) {
      throw new Error('VBAの呼び出し階層が上限を超えました。');
    }
    const scope = new Map();
    scope.set(proc.name.toLowerCase(), null);
    proc.params.forEach((p, idx) => {
      scope.set(p.toLowerCase(), argValues[idx] ?? null);
    });
    const ctx = {
      activeForm: activeForm ?? this.getActiveForm(),
      scope,
      onErrorResume: false,
      onErrorLabel: null,
      exited: false,
      loopBreak: false,
      gotoLabel: null,
    };
    this.callDepth++;
    try {
      await this.execBlock(proc, 0, proc.body.length, ctx);
      return scope.get(proc.name.toLowerCase()) ?? null;
    } finally {
      this.callDepth--;
    }
  }

  async execBlock(proc, start, end, ctx) {
    let i = start;
    while (i < end && !ctx.exited && !ctx.loopBreak) {
      this.tick();
      if (ctx.gotoLabel !== null) {
        const target = proc.labels.get(ctx.gotoLabel);
        ctx.gotoLabel = null;
        if (target !== undefined && target >= start && target < end) {
          i = target;
          continue;
        }
        return;
      }
      const line = proc.body[i];
      if (!line) {
        i++;
        continue;
      }
      const low = line.toLowerCase();

      if (/^dim\s+/i.test(line) || /^redim(\s+preserve)?\s+/i.test(line)) {
        i++;
        continue;
      }
      if (/^on\s+error\s+resume\s+next$/i.test(line)) {
        ctx.onErrorResume = true;
        i++;
        continue;
      }
      const onErrGoto = /^on\s+error\s+goto\s+([A-Za-z0-9_\u0080-\uffff]+)$/i.exec(line);
      if (onErrGoto) {
        ctx.onErrorResume = false;
        ctx.onErrorLabel = onErrGoto[1] === '0' ? null : onErrGoto[1].toLowerCase();
        i++;
        continue;
      }
      const gotoM = /^goto\s+([A-Za-z0-9_\u0080-\uffff]+)$/i.exec(line);
      if (gotoM) {
        ctx.gotoLabel = gotoM[1].toLowerCase();
        continue;
      }
      if (/^resume(\s+next)?/i.test(line)) {
        const rM = /^resume\s+([A-Za-z0-9_\u0080-\uffff]+)$/i.exec(line);
        if (rM && rM[1].toLowerCase() !== 'next') ctx.gotoLabel = rM[1].toLowerCase();
        else i++;
        continue;
      }
      if (/^exit\s+(sub|function)$/i.test(line)) {
        ctx.exited = true;
        return;
      }
      if (/^exit\s+(do|for)$/i.test(line)) {
        ctx.loopBreak = true;
        return;
      }

      // Block If ... Then
      if (/^If\s+.*\s+Then\s*$/i.test(line)) {
        const endIdx = findMatchingBlockEnd(proc.body, i);
        const branches = splitIfBranches(proc.body, i, endIdx);
        for (const br of branches) {
          if (br.cond === null || vbaTruthy(await this.evalExprString(br.cond, ctx.activeForm, ctx.scope))) {
            await this.execBlock(proc, br.start, br.end, ctx);
            break;
          }
        }
        i = endIdx + 1;
        continue;
      }

      // Single-line If ... Then stmt
      const singleIf = matchSingleLineIf(line);
      if (singleIf) {
        if (vbaTruthy(await this.evalExprString(singleIf.cond, ctx.activeForm, ctx.scope))) {
          await this.execSingleStatement(singleIf.rest, ctx);
        }
        i++;
        continue;
      }

      // Select Case
      if (/^Select\s+Case\s+/i.test(line)) {
        const endIdx = findMatchingBlockEnd(proc.body, i);
        const selector = await this.evalExprString(line.replace(/^Select\s+Case\s+/i, '').trim(), ctx.activeForm, ctx.scope);
        let depth = 0;
        const cases = [];
        for (let k = i + 1; k < endIdx; k++) {
          const l = proc.body[k];
          if (/^Select\s+Case\s+/i.test(l)) depth++;
          else if (/^End\s+Select$/i.test(l)) depth = Math.max(0, depth - 1);
          else if (depth === 0 && /^Case\s+/i.test(l)) {
            cases.push({ idx: k, spec: l.replace(/^Case\s+/i, '').trim() });
          }
        }
        for (let cIdx = 0; cIdx < cases.length; cIdx++) {
          const { idx, spec } = cases[cIdx];
          const nextIdx = cIdx + 1 < cases.length ? cases[cIdx + 1].idx : endIdx;
          let matched = false;
          if (/^Else$/i.test(spec)) {
            matched = true;
          } else {
            for (const part of splitTopLevelArgs(spec)) {
              const p = part.trim();
              const rangeM = /^(.*)\s+To\s+(.*)$/i.exec(p);
              if (rangeM) {
                const lo = await this.evalExprString(rangeM[1], ctx.activeForm, ctx.scope);
                const hi = await this.evalExprString(rangeM[2], ctx.activeForm, ctx.scope);
                if (vbaCmp(selector, lo) >= 0 && vbaCmp(selector, hi) <= 0) matched = true;
              } else {
                const v = await this.evalExprString(p, ctx.activeForm, ctx.scope);
                if (vbaEq(selector, v)) matched = true;
              }
            }
          }
          if (matched) {
            await this.execBlock(proc, idx + 1, nextIdx, ctx);
            break;
          }
        }
        i = endIdx + 1;
        continue;
      }

      // Do Until / Do While / Do ... Loop
      if (/^Do(\s+(Until|While)\s+.*)?$/i.test(line)) {
        const endIdx = findMatchingBlockEnd(proc.body, i);
        const untilM = /^Do\s+Until\s+(.*)$/i.exec(line);
        const whileM = /^Do\s+While\s+(.*)$/i.exec(line);
        const tail = proc.body[endIdx] ?? '';
        const tailUntilM = /^Loop\s+Until\s+(.*)$/i.exec(tail);
        const tailWhileM = /^Loop\s+While\s+(.*)$/i.exec(tail);
        while (!ctx.exited) {
          this.tick();
          if (untilM && vbaTruthy(await this.evalExprString(untilM[1], ctx.activeForm, ctx.scope))) break;
          if (whileM && !vbaTruthy(await this.evalExprString(whileM[1], ctx.activeForm, ctx.scope))) break;
          ctx.loopBreak = false;
          await this.execBlock(proc, i + 1, endIdx, ctx);
          if (ctx.loopBreak || ctx.exited || ctx.gotoLabel !== null) {
            ctx.loopBreak = false;
            break;
          }
          if (tailUntilM && vbaTruthy(await this.evalExprString(tailUntilM[1], ctx.activeForm, ctx.scope))) break;
          if (tailWhileM && !vbaTruthy(await this.evalExprString(tailWhileM[1], ctx.activeForm, ctx.scope))) break;
        }
        i = endIdx + 1;
        continue;
      }

      // For i = a To b [Step s] ... Next
      const forM = /^For\s+([A-Za-z_\u0080-\uffff][A-Za-z0-9_\u0080-\uffff]*)\s*=\s*(.+?)\s+To\s+(.+?)(?:\s+Step\s+(.+))?$/i.exec(line);
      if (forM) {
        const endIdx = findMatchingBlockEnd(proc.body, i);
        const varName = forM[1].toLowerCase();
        const startVal = toNum(await this.evalExprString(forM[2], ctx.activeForm, ctx.scope));
        const endVal = toNum(await this.evalExprString(forM[3], ctx.activeForm, ctx.scope));
        const stepVal = forM[4] ? toNum(await this.evalExprString(forM[4], ctx.activeForm, ctx.scope)) : 1;
        if (stepVal !== 0) {
          for (let v = startVal; stepVal > 0 ? v <= endVal : v >= endVal; v += stepVal) {
            this.tick();
            ctx.scope.set(varName, v);
            ctx.loopBreak = false;
            await this.execBlock(proc, i + 1, endIdx, ctx);
            if (ctx.loopBreak || ctx.exited || ctx.gotoLabel !== null) {
              ctx.loopBreak = false;
              break;
            }
          }
        }
        i = endIdx + 1;
        continue;
      }

      if (/^(End\s+If|End\s+Select|Else|ElseIf|Case|Next|Loop)\b/i.test(low)) {
        i++;
        continue;
      }

      try {
        await this.execSingleStatement(line, ctx);
      } catch (err) {
        if (ctx.onErrorResume) {
          i++;
          continue;
        }
        if (ctx.onErrorLabel && proc.labels.has(ctx.onErrorLabel)) {
          ctx.gotoLabel = ctx.onErrorLabel;
          continue;
        }
        throw err;
      }
      i++;
    }
  }

  async execSingleStatement(rawLine, ctx) {
    const line = rawLine.trim();
    if (!line) return;

    // Set x = New ADODB.Recordset / Command / CurrentProject.Connection
    const setM = /^Set\s+(.+?)\s*=\s*(.+)$/i.exec(line);
    if (setM) {
      const lhs = setM[1].trim();
      const rhs = setM[2].trim();
      let val;
      if (/^New\s+ADODB\.Recordset$/i.test(rhs)) {
        val = { __type: 'recordset', columns: [], rows: [], index: 0 };
      } else if (/^New\s+ADODB\.Command$/i.test(rhs)) {
        val = { __type: 'command', commandtext: '', activeconnection: null };
      } else if (/^CurrentProject\.Connection$/i.test(rhs)) {
        val = { __type: 'connection' };
      } else {
        val = await this.evalExprString(rhs, ctx.activeForm, ctx.scope);
      }
      await this.assignTarget(lhs, val, ctx.activeForm, ctx.scope);
      return;
    }

    // rs.Open CMD / sql
    const openM = /^([A-Za-z0-9_]+)\.Open\s+(.+)$/i.exec(line);
    if (openM) {
      const rs = ctx.scope.get(openM[1].toLowerCase());
      const args = splitTopLevelArgs(openM[2]);
      const src = await this.evalExprString(args[0], ctx.activeForm, ctx.scope);
      const rawSql = src && typeof src === 'object' && src.__type === 'command'
        ? (src.commandtext ?? src.CommandText ?? '')
        : toStr(src);
      const sql = normalizeAccessSql(rawSql);
      const res = await this.db.execSql(sql, []);
      if (rs && rs.__type === 'recordset') {
        rs.columns = res.columns ?? [];
        rs.rows = (res.rows ?? []).map(r => Object.fromEntries(rs.columns.map((c, i) => [c, r[i]])));
        rs.index = 0;
      }
      return;
    }

    const moveNextM = /^([A-Za-z0-9_]+)\.MoveNext$/i.exec(line);
    if (moveNextM) {
      const rs = ctx.scope.get(moveNextM[1].toLowerCase());
      if (rs && rs.__type === 'recordset') rs.index++;
      return;
    }
    const moveFirstM = /^([A-Za-z0-9_]+)\.MoveFirst$/i.exec(line);
    if (moveFirstM) {
      const rs = ctx.scope.get(moveFirstM[1].toLowerCase());
      if (rs && rs.__type === 'recordset') rs.index = 0;
      return;
    }
    const closeM = /^([A-Za-z0-9_]+)\.Close$/i.exec(line);
    if (closeM) {
      return;
    }
    const setFocusM = /^(.+)\.SetFocus$/i.exec(line);
    if (setFocusM) {
      const ref = this.resolveRef(parseExpr(setFocusM[1].trim()), ctx.activeForm, ctx.scope);
      if (ref?.kind === 'control') {
        this.activeControlName = ref.name;
        this.ui.onFocus(ref.form?.name ?? null, ref.name);
      }
      return;
    }

    // DoCmd.*
    const doCmdM = /^DoCmd\.([A-Za-z]+)(?:\s+(.*))?$/i.exec(line);
    if (doCmdM) {
      const cmd = doCmdM[1].toLowerCase();
      const args = doCmdM[2] ? splitTopLevelArgs(doCmdM[2]) : [];
      if (cmd === 'runmacro') {
        const mName = await this.evalExprString(args[0] ?? '', ctx.activeForm, ctx.scope);
        await this.runMacro(toStr(mName), ctx.activeForm);
      } else if (cmd === 'openform') {
        const fName = await this.evalExprString(args[0] ?? '', ctx.activeForm, ctx.scope);
        const where = args[3] ? await this.evalExprString(args[3], ctx.activeForm, ctx.scope) : undefined;
        await this.openForm(toStr(fName), { whereCondition: where ? toStr(where) : undefined });
      } else if (cmd === 'close') {
        const fName = args[1] ? await this.evalExprString(args[1], ctx.activeForm, ctx.scope) : undefined;
        await this.closeForm(fName ? toStr(fName) : undefined);
      } else if (cmd === 'runsql') {
        const rawSql = await this.evalExprString(args[0] ?? '', ctx.activeForm, ctx.scope);
        await this.db.execSql(normalizeAccessSql(toStr(rawSql)), []);
      } else if (cmd === 'runcommand') {
        const code = await this.evalExprString(args[0] ?? '', ctx.activeForm, ctx.scope);
        if (code === 190 || String(args[0] ?? '').toLowerCase().includes('accmdcopy')) {
          const form = this.getActiveForm();
          const text = form && this.activeControlName ? toStr(this.getControlValue(form, this.activeControlName)) : '';
          this.lastCopied = text;
          await this.ui.onCopy(text);
        }
      } else if (cmd === 'domenuitem') {
        // acFormBar, acEditMenu, 10 (copy)
        const form = this.getActiveForm();
        if (form && this.activeControlName) {
          const text = toStr(this.getControlValue(form, this.activeControlName));
          this.lastCopied = text;
          await this.ui.onCopy(text);
        }
      } else if (cmd === 'gotorecord') {
        const rec = args[2] ? await this.evalExprString(args[2], ctx.activeForm, ctx.scope) : 'next';
        await this.gotoRecord(ctx.activeForm, rec);
      }
      return;
    }

    // MsgBox
    const msgM = /^MsgBox\s+(.+)$/i.exec(line);
    if (msgM) {
      const val = await this.evalExprString(msgM[1], ctx.activeForm, ctx.scope);
      this.notifyMessage(val);
      return;
    }

    // Assignment lhs = rhs
    const eqIdx = findAssignmentOp(line);
    if (eqIdx > 0) {
      const lhs = line.slice(0, eqIdx).trim();
      const rhs = line.slice(eqIdx + 1).trim();
      const val = await this.evalExprString(rhs, ctx.activeForm, ctx.scope);
      await this.assignTarget(lhs, val, ctx.activeForm, ctx.scope);
      return;
    }

    // Call proc(...) or bare sub call
    const callM = /^(?:Call\s+)?([A-Za-z_\u0080-\uffff][A-Za-z0-9_\u0080-\uffff]*)(?:\s*\((.*)\)|\s+(.*))?$/i.exec(line);
    if (callM) {
      const fnName = callM[1];
      const rawArgs = callM[2] ?? callM[3] ?? '';
      const argVals = [];
      if (rawArgs.trim()) {
        for (const a of splitTopLevelArgs(rawArgs)) {
          argVals.push(await this.evalExprString(a, ctx.activeForm, ctx.scope));
        }
      }
      await this.callFunction(fnName, argVals, ctx.activeForm);
    }
  }
}
