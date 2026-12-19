/**
 * Self-contained ANSI / VT100 Terminal Emulator & `minosd` PTY Shell Lens (`>_ Shell`).
 * Zero external dependencies — pure ES module running identically in browsers and Node tests.
 */

const ANSI_16_PALETTE = [
  '#1e2430', // 0 black
  '#f87171', // 1 red
  '#34d399', // 2 green
  '#fbbf24', // 3 yellow
  '#60a5fa', // 4 blue
  '#c084fc', // 5 magenta
  '#22d3ee', // 6 cyan
  '#e2e8f0', // 7 white
  '#64748b', // 8 bright black
  '#fca5a5', // 9 bright red
  '#6ee7b7', // 10 bright green
  '#fde68a', // 11 bright yellow
  '#93c5fd', // 12 bright blue
  '#d8b4fe', // 13 bright magenta
  '#67e8f9', // 14 bright cyan
  '#f8fafc', // 15 bright white
];

const B64_ALPHABET = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
const B64_LOOKUP = (() => {
  const table = new Int16Array(128).fill(-1);
  for (let i = 0; i < B64_ALPHABET.length; i += 1) {
    table[B64_ALPHABET.charCodeAt(i)] = i;
  }
  table['-'.charCodeAt(0)] = 62;
  table['_'.charCodeAt(0)] = 63;
  return table;
})();

const UTF8_ENCODER = new TextEncoder();
const UTF8_DECODER = new TextDecoder('utf-8', { fatal: false });

/**
 * Encode a `Uint8Array` into standard RFC 4648 base64 without relying on Node `Buffer` or `btoa` limits.
 */
export function encodeBase64Bytes(bytes) {
  const u8 = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes || []);
  const len = u8.length;
  let out = '';
  for (let i = 0; i < len; i += 3) {
    const b0 = u8[i];
    const hasB1 = i + 1 < len;
    const hasB2 = i + 2 < len;
    const b1 = hasB1 ? u8[i + 1] : 0;
    const b2 = hasB2 ? u8[i + 2] : 0;
    const triplet = (b0 << 16) | (b1 << 8) | b2;
    out += B64_ALPHABET[(triplet >> 18) & 0x3f];
    out += B64_ALPHABET[(triplet >> 12) & 0x3f];
    out += hasB1 ? B64_ALPHABET[(triplet >> 6) & 0x3f] : '=';
    out += hasB2 ? B64_ALPHABET[triplet & 0x3f] : '=';
  }
  return out;
}

/**
 * Decode a standard base64 string into a `Uint8Array`.
 */
export function decodeBase64Bytes(b64) {
  if (typeof b64 !== 'string' || b64.length === 0) {
    return new Uint8Array(0);
  }
  const sextets = [];
  for (let i = 0; i < b64.length; i += 1) {
    const code = b64.charCodeAt(i);
    if (code === 61 /* '=' */) break;
    if (code < 128) {
      const val = B64_LOOKUP[code];
      if (val >= 0) sextets.push(val);
    }
  }
  const byteLen = Math.floor((sextets.length * 3) / 4);
  const out = new Uint8Array(byteLen);
  let outIdx = 0;
  for (let i = 0; i + 1 < sextets.length; i += 4) {
    const s0 = sextets[i];
    const s1 = sextets[i + 1];
    const s2 = i + 2 < sextets.length ? sextets[i + 2] : 0;
    const s3 = i + 3 < sextets.length ? sextets[i + 3] : 0;
    const n = (s0 << 18) | (s1 << 12) | (s2 << 6) | s3;
    if (outIdx < byteLen) out[outIdx++] = (n >> 16) & 0xff;
    if (outIdx < byteLen) out[outIdx++] = (n >> 8) & 0xff;
    if (outIdx < byteLen) out[outIdx++] = n & 0xff;
  }
  return out;
}

export function encodeBase64Utf8(text) {
  return encodeBase64Bytes(UTF8_ENCODER.encode(String(text ?? '')));
}

export function decodeBase64Utf8(b64) {
  return UTF8_DECODER.decode(decodeBase64Bytes(b64));
}

/**
 * Convert an xterm 256-color palette index (0..255) into a `#rrggbb` hex string.
 */
export function ansi256ToHex(index) {
  const n = Number(index);
  if (!Number.isFinite(n) || n < 0 || n > 255) return null;
  const idx = Math.trunc(n);
  if (idx < 16) {
    return ANSI_16_PALETTE[idx];
  }
  if (idx < 232) {
    const cube = idx - 16;
    const rStep = Math.floor(cube / 36);
    const gStep = Math.floor((cube % 36) / 6);
    const bStep = cube % 6;
    const levels = [0, 95, 135, 175, 215, 255];
    return rgbToHex(levels[rStep], levels[gStep], levels[bStep]);
  }
  const gray = 8 + (idx - 232) * 10;
  return rgbToHex(gray, gray, gray);
}

export function rgbToHex(r, g, b) {
  const clamp = (v) => Math.max(0, Math.min(255, Math.trunc(Number(v) || 0)));
  const hex = (v) => clamp(v).toString(16).padStart(2, '0');
  return `#${hex(r)}${hex(g)}${hex(b)}`;
}

function escapeHtml(text) {
  return String(text)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

function makeEmptyStyle() {
  return {
    fg: null,
    bg: null,
    bold: false,
    dim: false,
    underline: false,
    inverse: false,
  };
}

function cloneStyle(style) {
  return {
    fg: style.fg,
    bg: style.bg,
    bold: style.bold,
    dim: style.dim,
    underline: style.underline,
    inverse: style.inverse,
  };
}

function stylesEqual(a, b) {
  return (
    a.fg === b.fg &&
    a.bg === b.bg &&
    a.bold === b.bold &&
    a.dim === b.dim &&
    a.underline === b.underline &&
    a.inverse === b.inverse
  );
}

function makeBlankCell(style = null) {
  return {
    ch: ' ',
    fg: style ? style.fg : null,
    bg: style ? style.bg : null,
    bold: false,
    dim: false,
    underline: false,
    inverse: false,
  };
}

function makeRow(cols, fillStyle = null) {
  const row = new Array(cols);
  for (let c = 0; c < cols; c += 1) {
    row[c] = makeBlankCell(fillStyle);
  }
  return row;
}

/**
 * Translate a DOM KeyboardEvent (or plain key descriptor) into a raw VT100 input string,
 * or `null` if the key combination should be left to the browser / Hood Latch global shortcuts.
 */
export function encodeTerminalKeyEvent(event) {
  if (!event) return null;

  const { key = '', code = '', ctrlKey = false, altKey = false, metaKey = false, shiftKey = false } = event;

  // Never swallow Hood Latch global shortcuts (`Ctrl+Backquote` / `Ctrl+Shift+Backquote`)
  if (ctrlKey && !altKey && !metaKey && (code === 'Backquote' || key === '`' || key === '~')) {
    return null;
  }

  // Allow native OS/browser copy/paste/reload shortcuts with Meta (Cmd on macOS)
  if (metaKey) {
    return null;
  }

  if (ctrlKey && !altKey) {
    if (key === 'c' || key === 'C') return '\x03';
    if (key === 'd' || key === 'D') return '\x04';
    if (key === 'l' || key === 'L') return '\x0c';
    if (key === 'z' || key === 'Z') return '\x1a';
    if (key === ' ') return '\x00';
    if (key === '[') return '\x1b';
    if (key === '\\') return '\x1c';
    if (key === ']') return '\x1d';
    if (key.length === 1) {
      const upper = key.toUpperCase().charCodeAt(0);
      if (upper >= 65 && upper <= 90) {
        return String.fromCharCode(upper - 64);
      }
    }
    return null;
  }

  switch (key) {
    case 'Enter':
      return '\r';
    case 'Backspace':
      return altKey ? '\x1b\x7f' : '\x7f';
    case 'Tab':
      return shiftKey ? '\x1b[Z' : '\t';
    case 'Escape':
      return '\x1b';
    case 'ArrowUp':
      return '\x1b[A';
    case 'ArrowDown':
      return '\x1b[B';
    case 'ArrowRight':
      return '\x1b[C';
    case 'ArrowLeft':
      return '\x1b[D';
    case 'Home':
      return '\x1b[H';
    case 'End':
      return '\x1b[F';
    case 'Insert':
      return '\x1b[2~';
    case 'Delete':
      return '\x1b[3~';
    case 'PageUp':
      return '\x1b[5~';
    case 'PageDown':
      return '\x1b[6~';
    default:
      break;
  }

  if (key.length === 1) {
    return altKey ? `\x1b${key}` : key;
  }
  // Multi-codepoint grapheme cluster (e.g. emoji or composed dead-key input)
  if (key.length > 1 && !/^[A-Z][a-zA-Z0-9]+$/.test(key)) {
    return key;
  }
  return null;
}

const STATE_GROUND = 0;
const STATE_ESC = 1;
const STATE_CSI = 2;
const STATE_OSC = 3;
const STATE_OSC_ESC = 4;
const STATE_CHARSET = 5;

/**
 * Pure JavaScript ANSI / VT100 terminal screen state machine with 2,000-line scrollback buffer.
 */
export class Vt100Screen {
  constructor({ cols = 100, rows = 30, maxScrollback = 2000, onTitleChange = null } = {}) {
    this.cols = Math.max(2, Math.trunc(cols));
    this.rows = Math.max(1, Math.trunc(rows));
    this.maxScrollback = Math.max(0, Math.trunc(maxScrollback));
    this.onTitleChange = onTitleChange;
    this._decoder = new TextDecoder('utf-8', { fatal: false });
    this.reset();
  }

  reset() {
    this.grid = Array.from({ length: this.rows }, () => makeRow(this.cols));
    this.scrollback = [];
    this.cursorRow = 0;
    this.cursorCol = 0;
    this.cursorVisible = true;
    this.wrapPending = false;
    this.style = makeEmptyStyle();
    this.savedCursor = { row: 0, col: 0, style: makeEmptyStyle() };
    this.scrollTop = 0;
    this.scrollBottom = this.rows - 1;
    this.title = '';
    this._altBufferActive = false;
    this._primaryBackup = null;
    this._state = STATE_GROUND;
    this._csiBuffer = '';
    this._oscBuffer = '';
    this._decoder = new TextDecoder('utf-8', { fatal: false });
  }

  clear() {
    this.grid = Array.from({ length: this.rows }, () => makeRow(this.cols));
    this.scrollback = [];
    this.cursorRow = 0;
    this.cursorCol = 0;
    this.wrapPending = false;
  }

  resize(nextCols, nextRows) {
    const cols = Math.max(2, Math.trunc(nextCols));
    const rows = Math.max(1, Math.trunc(nextRows));
    if (cols === this.cols && rows === this.rows) return;

    const nextGrid = Array.from({ length: rows }, (_, r) => {
      const row = makeRow(cols);
      if (r < this.grid.length) {
        const src = this.grid[r];
        const copyCols = Math.min(cols, src.length);
        for (let c = 0; c < copyCols; c += 1) {
          row[c] = { ...src[c] };
        }
      }
      return row;
    });

    // If shrinking vertically and cursor was below new bottom, push evicted top rows to scrollback
    if (rows < this.rows && this.cursorRow >= rows) {
      const overflow = this.cursorRow - rows + 1;
      for (let i = 0; i < overflow && i < this.grid.length; i += 1) {
        if (!this._altBufferActive) {
          this._pushScrollbackRow(this.grid[i]);
        }
      }
      for (let r = 0; r < rows; r += 1) {
        const srcIdx = r + overflow;
        const row = makeRow(cols);
        if (srcIdx < this.grid.length) {
          const src = this.grid[srcIdx];
          const copyCols = Math.min(cols, src.length);
          for (let c = 0; c < copyCols; c += 1) {
            row[c] = { ...src[c] };
          }
        }
        nextGrid[r] = row;
      }
      this.cursorRow = rows - 1;
    }

    this.cols = cols;
    this.rows = rows;
    this.grid = nextGrid;
    this.cursorRow = Math.max(0, Math.min(rows - 1, this.cursorRow));
    this.cursorCol = Math.max(0, Math.min(cols - 1, this.cursorCol));
    this.scrollTop = 0;
    this.scrollBottom = rows - 1;
    this.wrapPending = false;
  }

  writeBytes(bytes) {
    const u8 = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes || []);
    if (u8.length === 0) return;
    const decoded = this._decoder.decode(u8, { stream: true });
    if (decoded) this.write(decoded);
  }

  writeBase64(b64) {
    if (!b64) return;
    this.writeBytes(decodeBase64Bytes(b64));
  }

  write(input) {
    const str = String(input ?? '');
    for (const ch of str) {
      const code = ch.codePointAt(0);
      this._processChar(ch, code);
    }
  }

  _processChar(ch, code) {
    switch (this._state) {
      case STATE_GROUND:
        this._handleGround(ch, code);
        break;
      case STATE_ESC:
        this._handleEsc(ch, code);
        break;
      case STATE_CSI:
        this._handleCsi(ch, code);
        break;
      case STATE_OSC:
        if (code === 0x07) {
          this._finishOsc();
          this._state = STATE_GROUND;
        } else if (code === 0x1b) {
          this._state = STATE_OSC_ESC;
        } else if (this._oscBuffer.length < 4096) {
          this._oscBuffer += ch;
        }
        break;
      case STATE_OSC_ESC:
        if (ch === '\\') {
          this._finishOsc();
          this._state = STATE_GROUND;
        } else {
          this._finishOsc();
          this._state = STATE_ESC;
          this._handleEsc(ch, code);
        }
        break;
      case STATE_CHARSET:
        // Consume single charset designator byte (e.g. `ESC ( B` or `ESC ( 0`)
        this._state = STATE_GROUND;
        break;
      default:
        this._state = STATE_GROUND;
        break;
    }
  }

  _handleGround(ch, code) {
    if (code === 0x1b) {
      this._state = STATE_ESC;
      return;
    }
    if (code === 0x0d) {
      // CR
      this.cursorCol = 0;
      this.wrapPending = false;
      return;
    }
    if (code === 0x0a || code === 0x0b || code === 0x0c) {
      // LF / VT / FF
      this._lineFeed();
      return;
    }
    if (code === 0x08) {
      // BS
      if (this.wrapPending) {
        this.wrapPending = false;
      } else if (this.cursorCol > 0) {
        this.cursorCol -= 1;
      }
      return;
    }
    if (code === 0x09) {
      // TAB
      this.wrapPending = false;
      const nextStop = (Math.floor(this.cursorCol / 8) + 1) * 8;
      this.cursorCol = Math.min(this.cols - 1, nextStop);
      return;
    }
    if (code < 0x20 || code === 0x7f) {
      // Ignore BEL / NUL / other C0 control codes
      return;
    }

    if (this.wrapPending) {
      this.cursorCol = 0;
      this._lineFeed();
      this.wrapPending = false;
    }

    const row = this.grid[this.cursorRow];
    if (row && this.cursorCol < this.cols) {
      row[this.cursorCol] = {
        ch,
        fg: this.style.fg,
        bg: this.style.bg,
        bold: this.style.bold,
        dim: this.style.dim,
        underline: this.style.underline,
        inverse: this.style.inverse,
      };
    }

    if (this.cursorCol + 1 >= this.cols) {
      this.wrapPending = true;
    } else {
      this.cursorCol += 1;
    }
  }

  _handleEsc(ch) {
    if (ch === '[') {
      this._csiBuffer = '';
      this._state = STATE_CSI;
      return;
    }
    if (ch === ']') {
      this._oscBuffer = '';
      this._state = STATE_OSC;
      return;
    }
    if (ch === '(' || ch === ')' || ch === '*' || ch === '+') {
      this._state = STATE_CHARSET;
      return;
    }
    if (ch === '7') {
      this.savedCursor = {
        row: this.cursorRow,
        col: this.cursorCol,
        style: cloneStyle(this.style),
      };
      this._state = STATE_GROUND;
      return;
    }
    if (ch === '8') {
      this.cursorRow = Math.min(this.rows - 1, Math.max(0, this.savedCursor.row));
      this.cursorCol = Math.min(this.cols - 1, Math.max(0, this.savedCursor.col));
      this.style = cloneStyle(this.savedCursor.style);
      this.wrapPending = false;
      this._state = STATE_GROUND;
      return;
    }
    if (ch === 'D') {
      this._lineFeed();
      this._state = STATE_GROUND;
      return;
    }
    if (ch === 'E') {
      this.cursorCol = 0;
      this._lineFeed();
      this._state = STATE_GROUND;
      return;
    }
    if (ch === 'M') {
      this._reverseIndex();
      this._state = STATE_GROUND;
      return;
    }
    if (ch === 'c') {
      this.reset();
      return;
    }
    this._state = STATE_GROUND;
  }

  _handleCsi(ch, code) {
    // Abort CSI on unexpected ESC and start a fresh escape sequence
    if (code === 0x1b) {
      this._csiBuffer = '';
      this._state = STATE_ESC;
      return;
    }
    // Parameter + intermediate bytes: 0x20..0x3f
    if (code >= 0x20 && code <= 0x3f) {
      if (this._csiBuffer.length < 256) {
        this._csiBuffer += ch;
      }
      return;
    }
    // Final byte: 0x40..0x7e
    if (code >= 0x40 && code <= 0x7e) {
      const raw = this._csiBuffer;
      this._csiBuffer = '';
      this._state = STATE_GROUND;
      this._dispatchCsi(raw, ch);
      return;
    }
    // Ignore C0 controls embedded inside CSI (except CR/LF/BS which execute immediately in VT100)
    if (code === 0x08 || code === 0x0a || code === 0x0d) {
      this._handleGround(ch, code);
    }
  }

  _dispatchCsi(rawParams, finalCh) {
    let paramsPart = rawParams;
    let prefix = '';
    if (paramsPart.startsWith('?') || paramsPart.startsWith('>')) {
      prefix = paramsPart[0];
      paramsPart = paramsPart.slice(1);
    }
    // Strip trailing intermediate bytes (0x20..0x2f)
    paramsPart = paramsPart.replace(/[\x20-\x2f]+$/g, '');

    const parseNums = (defaultVal = 0) => {
      if (!paramsPart) return [];
      return paramsPart.split(';').map((tok) => {
        if (tok === '') return defaultVal;
        const n = Number.parseInt(tok, 10);
        return Number.isFinite(n) ? n : defaultVal;
      });
    };

    if (prefix === '?') {
      const modes = parseNums(0);
      const enable = finalCh === 'h';
      const disable = finalCh === 'l';
      if (enable || disable) {
        for (const mode of modes) {
          if (mode === 25) {
            this.cursorVisible = enable;
          } else if (mode === 1049 || mode === 1047 || mode === 47) {
            this._setAltScreen(enable);
          }
        }
      }
      return;
    }

    const nums = parseNums(0);
    const p1 = (def = 1) => Math.max(1, nums[0] || def);

    switch (finalCh) {
      case 'A': {
        // CUU - Cursor Up
        this.wrapPending = false;
        this.cursorRow = Math.max(0, this.cursorRow - p1(1));
        break;
      }
      case 'B': {
        // CUD - Cursor Down
        this.wrapPending = false;
        this.cursorRow = Math.min(this.rows - 1, this.cursorRow + p1(1));
        break;
      }
      case 'C': {
        // CUF - Cursor Forward
        this.wrapPending = false;
        this.cursorCol = Math.min(this.cols - 1, this.cursorCol + p1(1));
        break;
      }
      case 'D': {
        // CUB - Cursor Back
        this.wrapPending = false;
        this.cursorCol = Math.max(0, this.cursorCol - p1(1));
        break;
      }
      case 'E': {
        // CNL - Cursor Next Line
        this.wrapPending = false;
        this.cursorRow = Math.min(this.rows - 1, this.cursorRow + p1(1));
        this.cursorCol = 0;
        break;
      }
      case 'F': {
        // CPL - Cursor Previous Line
        this.wrapPending = false;
        this.cursorRow = Math.max(0, this.cursorRow - p1(1));
        this.cursorCol = 0;
        break;
      }
      case 'G':
      case '`': {
        // CHA - Cursor Horizontal Absolute (1-based)
        this.wrapPending = false;
        this.cursorCol = Math.min(this.cols - 1, Math.max(0, p1(1) - 1));
        break;
      }
      case 'd': {
        // VPA - Vertical Line Position Absolute (1-based)
        this.wrapPending = false;
        this.cursorRow = Math.min(this.rows - 1, Math.max(0, p1(1) - 1));
        break;
      }
      case 'H':
      case 'f': {
        // CUP / HVP - Cursor Position (1-based row;col)
        this.wrapPending = false;
        const row1 = Math.max(1, nums[0] || 1);
        const col1 = Math.max(1, nums[1] || 1);
        this.cursorRow = Math.min(this.rows - 1, row1 - 1);
        this.cursorCol = Math.min(this.cols - 1, col1 - 1);
        break;
      }
      case 'J': {
        // ED - Erase in Display
        this.wrapPending = false;
        this._eraseInDisplay(nums[0] || 0);
        break;
      }
      case 'K': {
        // EL - Erase in Line
        this.wrapPending = false;
        this._eraseInLine(nums[0] || 0);
        break;
      }
      case 'X': {
        // ECH - Erase Characters
        const count = p1(1);
        const row = this.grid[this.cursorRow];
        for (let c = this.cursorCol; c < Math.min(this.cols, this.cursorCol + count); c += 1) {
          row[c] = makeBlankCell(this.style);
        }
        break;
      }
      case 'P': {
        // DCH - Delete Characters
        const count = p1(1);
        const row = this.grid[this.cursorRow];
        row.splice(this.cursorCol, count);
        while (row.length < this.cols) {
          row.push(makeBlankCell(this.style));
        }
        break;
      }
      case '@': {
        // ICH - Insert Blank Characters
        const count = p1(1);
        const row = this.grid[this.cursorRow];
        const blanks = Array.from({ length: count }, () => makeBlankCell(this.style));
        row.splice(this.cursorCol, 0, ...blanks);
        row.length = this.cols;
        break;
      }
      case 'L': {
        // IL - Insert Lines
        const count = p1(1);
        if (this.cursorRow >= this.scrollTop && this.cursorRow <= this.scrollBottom) {
          for (let i = 0; i < count; i += 1) {
            this.grid.splice(this.scrollBottom, 1);
            this.grid.splice(this.cursorRow, 0, makeRow(this.cols, this.style));
          }
        }
        break;
      }
      case 'M': {
        // DL - Delete Lines
        const count = p1(1);
        if (this.cursorRow >= this.scrollTop && this.cursorRow <= this.scrollBottom) {
          for (let i = 0; i < count; i += 1) {
            this.grid.splice(this.cursorRow, 1);
            this.grid.splice(this.scrollBottom, 0, makeRow(this.cols, this.style));
          }
        }
        break;
      }
      case 'S': {
        // SU - Scroll Up
        const count = p1(1);
        for (let i = 0; i < count; i += 1) {
          this._scrollRegionUp();
        }
        break;
      }
      case 'T': {
        // SD - Scroll Down
        const count = p1(1);
        for (let i = 0; i < count; i += 1) {
          this._scrollRegionDown();
        }
        break;
      }
      case 'r': {
        // DECSTBM - Set Top and Bottom Margins
        const top = Math.max(1, nums[0] || 1) - 1;
        const bottom = Math.min(this.rows, nums[1] || this.rows) - 1;
        if (top < bottom) {
          this.scrollTop = top;
          this.scrollBottom = bottom;
          this.cursorRow = 0;
          this.cursorCol = 0;
          this.wrapPending = false;
        }
        break;
      }
      case 's': {
        this.savedCursor = {
          row: this.cursorRow,
          col: this.cursorCol,
          style: cloneStyle(this.style),
        };
        break;
      }
      case 'u': {
        this.cursorRow = Math.min(this.rows - 1, Math.max(0, this.savedCursor.row));
        this.cursorCol = Math.min(this.cols - 1, Math.max(0, this.savedCursor.col));
        this.style = cloneStyle(this.savedCursor.style);
        this.wrapPending = false;
        break;
      }
      case 'm': {
        this._applySgr(paramsPart);
        break;
      }
      default:
        break;
    }
  }

  _applySgr(paramsPart) {
    if (!paramsPart) {
      this.style = makeEmptyStyle();
      return;
    }
    // Normalize colon sub-parameters (e.g. `38:2::r:g:b` or `38:5:n`) into flat integer tokens
    const normalized = paramsPart.replace(/::/g, ':').replace(/:/g, ';');
    const tokens = normalized.split(';').map((t) => {
      if (t === '') return 0;
      const n = Number.parseInt(t, 10);
      return Number.isFinite(n) ? n : 0;
    });

    for (let i = 0; i < tokens.length; i += 1) {
      const code = tokens[i];
      if (code === 0) {
        this.style = makeEmptyStyle();
      } else if (code === 1) {
        this.style.bold = true;
      } else if (code === 2) {
        this.style.dim = true;
      } else if (code === 4) {
        this.style.underline = true;
      } else if (code === 7) {
        this.style.inverse = true;
      } else if (code === 22) {
        this.style.bold = false;
        this.style.dim = false;
      } else if (code === 24) {
        this.style.underline = false;
      } else if (code === 27) {
        this.style.inverse = false;
      } else if (code >= 30 && code <= 37) {
        this.style.fg = ANSI_16_PALETTE[code - 30];
      } else if (code === 39) {
        this.style.fg = null;
      } else if (code >= 40 && code <= 47) {
        this.style.bg = ANSI_16_PALETTE[code - 40];
      } else if (code === 49) {
        this.style.bg = null;
      } else if (code >= 90 && code <= 97) {
        this.style.fg = ANSI_16_PALETTE[8 + (code - 90)];
      } else if (code >= 100 && code <= 107) {
        this.style.bg = ANSI_16_PALETTE[8 + (code - 100)];
      } else if (code === 38 || code === 48) {
        const isFg = code === 38;
        const mode = tokens[i + 1];
        if (mode === 5 && i + 2 < tokens.length) {
          const hex = ansi256ToHex(tokens[i + 2]);
          if (hex) {
            if (isFg) this.style.fg = hex;
            else this.style.bg = hex;
          }
          i += 2;
        } else if (mode === 2 && i + 4 < tokens.length) {
          const hex = rgbToHex(tokens[i + 2], tokens[i + 3], tokens[i + 4]);
          if (isFg) this.style.fg = hex;
          else this.style.bg = hex;
          i += 4;
        }
      }
    }
  }

  _finishOsc() {
    const raw = this._oscBuffer;
    this._oscBuffer = '';
    const semi = raw.indexOf(';');
    if (semi < 0) return;
    const cmd = raw.slice(0, semi).trim();
    const payload = raw.slice(semi + 1);
    if (cmd === '0' || cmd === '1' || cmd === '2') {
      this.title = payload;
      if (typeof this.onTitleChange === 'function') {
        this.onTitleChange(payload);
      }
    }
  }

  _setAltScreen(enable) {
    if (enable && !this._altBufferActive) {
      this._primaryBackup = {
        grid: this.grid.map((r) => r.map((cell) => ({ ...cell }))),
        cursorRow: this.cursorRow,
        cursorCol: this.cursorCol,
        style: cloneStyle(this.style),
        scrollTop: this.scrollTop,
        scrollBottom: this.scrollBottom,
      };
      this._altBufferActive = true;
      this.grid = Array.from({ length: this.rows }, () => makeRow(this.cols));
      this.cursorRow = 0;
      this.cursorCol = 0;
      this.scrollTop = 0;
      this.scrollBottom = this.rows - 1;
      this.wrapPending = false;
    } else if (!enable && this._altBufferActive) {
      this._altBufferActive = false;
      if (this._primaryBackup) {
        this.cursorRow = Math.min(this.rows - 1, this._primaryBackup.cursorRow);
        this.cursorCol = Math.min(this.cols - 1, this._primaryBackup.cursorCol);
        this.style = cloneStyle(this._primaryBackup.style);
        this.grid = this._primaryBackup.grid;
        this._primaryBackup = null;
        this.resize(this.cols, this.rows);
      }
      this.scrollTop = 0;
      this.scrollBottom = this.rows - 1;
      this.wrapPending = false;
    }
  }

  _eraseInDisplay(mode) {
    if (mode === 2 || mode === 3) {
      for (let r = 0; r < this.rows; r += 1) {
        this.grid[r] = makeRow(this.cols, this.style);
      }
      if (mode === 3) {
        this.scrollback = [];
      }
      return;
    }
    if (mode === 0) {
      this._eraseInLine(0);
      for (let r = this.cursorRow + 1; r < this.rows; r += 1) {
        this.grid[r] = makeRow(this.cols, this.style);
      }
      return;
    }
    if (mode === 1) {
      for (let r = 0; r < this.cursorRow; r += 1) {
        this.grid[r] = makeRow(this.cols, this.style);
      }
      this._eraseInLine(1);
    }
  }

  _eraseInLine(mode) {
    const row = this.grid[this.cursorRow];
    if (!row) return;
    if (mode === 0) {
      for (let c = this.cursorCol; c < this.cols; c += 1) {
        row[c] = makeBlankCell(this.style);
      }
    } else if (mode === 1) {
      for (let c = 0; c <= this.cursorCol && c < this.cols; c += 1) {
        row[c] = makeBlankCell(this.style);
      }
    } else if (mode === 2) {
      for (let c = 0; c < this.cols; c += 1) {
        row[c] = makeBlankCell(this.style);
      }
    }
  }

  _lineFeed() {
    this.wrapPending = false;
    if (this.cursorRow === this.scrollBottom) {
      this._scrollRegionUp();
    } else if (this.cursorRow < this.rows - 1) {
      this.cursorRow += 1;
    }
  }

  _reverseIndex() {
    this.wrapPending = false;
    if (this.cursorRow === this.scrollTop) {
      this._scrollRegionDown();
    } else if (this.cursorRow > 0) {
      this.cursorRow -= 1;
    }
  }

  _scrollRegionUp() {
    const [evicted] = this.grid.splice(this.scrollTop, 1);
    if (this.scrollTop === 0 && !this._altBufferActive && evicted) {
      this._pushScrollbackRow(evicted);
    }
    this.grid.splice(this.scrollBottom, 0, makeRow(this.cols, this.style));
  }

  _scrollRegionDown() {
    this.grid.splice(this.scrollBottom, 1);
    this.grid.splice(this.scrollTop, 0, makeRow(this.cols, this.style));
  }

  _pushScrollbackRow(row) {
    if (this.maxScrollback <= 0) return;
    this.scrollback.push(row.map((cell) => ({ ...cell })));
    if (this.scrollback.length > this.maxScrollback) {
      const excess = this.scrollback.length - this.maxScrollback;
      this.scrollback.splice(0, excess);
    }
  }

  getCell(row, col) {
    const r = this.grid[row];
    if (!r || !r[col]) return null;
    return { ...r[col] };
  }

  getLineText(rowIndex, { trimRight = true } = {}) {
    const row = this.grid[rowIndex];
    if (!row) return '';
    const raw = row.map((c) => c.ch).join('');
    return trimRight ? raw.replace(/\s+$/g, '') : raw;
  }

  toPlainText({ includeScrollback = false, trimRight = true } = {}) {
    const rows = includeScrollback ? [...this.scrollback, ...this.grid] : this.grid;
    const lines = rows.map((row) => {
      const s = row.map((c) => c.ch).join('');
      return trimRight ? s.replace(/\s+$/g, '') : s;
    });
    while (lines.length > 1 && lines[lines.length - 1] === '') {
      lines.pop();
    }
    return lines.join('\n');
  }

  toHtml({ includeCursor = true, includeScrollback = true } = {}) {
    const parts = [];
    if (includeScrollback && !this._altBufferActive && this.scrollback.length > 0) {
      for (let i = 0; i < this.scrollback.length; i += 1) {
        parts.push(
          `<div class="hl-term-line hl-term-line-scrollback">${renderRowSpans(this.scrollback[i], -1)}</div>`
        );
      }
    }
    for (let r = 0; r < this.grid.length; r += 1) {
      const cursorCol =
        includeCursor && this.cursorVisible && r === this.cursorRow ? this.cursorCol : -1;
      parts.push(`<div class="hl-term-line">${renderRowSpans(this.grid[r], cursorCol)}</div>`);
    }
    return parts.join('');
  }
}

function cellCssStyle(cell) {
  let fg = cell.fg;
  let bg = cell.bg;
  if (cell.inverse) {
    const swappedFg = bg || '#070a0f';
    const swappedBg = fg || '#e2e8f0';
    fg = swappedFg;
    bg = swappedBg;
  }
  const declarations = [];
  if (fg) declarations.push(`color:${fg}`);
  if (bg) declarations.push(`background-color:${bg}`);
  if (cell.bold) declarations.push('font-weight:700');
  if (cell.dim) declarations.push('opacity:0.62');
  if (cell.underline) declarations.push('text-decoration:underline');
  return declarations.join(';');
}

function renderRowSpans(row, cursorCol) {
  let lastNonSpace = row.length - 1;
  while (
    lastNonSpace >= 0 &&
    lastNonSpace !== cursorCol &&
    row[lastNonSpace].ch === ' ' &&
    !row[lastNonSpace].bg &&
    !row[lastNonSpace].inverse &&
    !row[lastNonSpace].underline
  ) {
    lastNonSpace -= 1;
  }

  if (lastNonSpace < 0 && cursorCol < 0) {
    return '';
  }

  const end = Math.max(lastNonSpace, cursorCol);
  let html = '';
  let runText = '';
  let runStyle = null;

  const flushRun = () => {
    if (!runText) return;
    const css = cellCssStyle(runStyle);
    const escaped = escapeHtml(runText);
    html += css ? `<span style="${css}">${escaped}</span>` : escaped;
    runText = '';
    runStyle = null;
  };

  for (let c = 0; c <= end && c < row.length; c += 1) {
    const cell = row[c];
    if (c === cursorCol) {
      flushRun();
      const css = cellCssStyle(cell);
      const styleAttr = css ? ` style="${css}"` : '';
      html += `<span class="hl-term-cursor"${styleAttr}>${escapeHtml(cell.ch || ' ')}</span>`;
      continue;
    }
    if (runStyle && stylesEqual(runStyle, cell)) {
      runText += cell.ch;
    } else {
      flushRun();
      runStyle = cell;
      runText = cell.ch;
    }
  }
  flushRun();
  return html;
}

/**
 * Interactive `>_ Shell` lens view connected to `minosd.pty.*` RPCs and live `pty.output` frames.
 */
export class TerminalLensView {
  constructor({
    container,
    bubble,
    snapshot = null,
    rpc,
    subscribe = null,
    initialCols = 100,
    initialRows = 30,
  }) {
    this.container = container;
    this.bubble = bubble || {};
    this.snapshot = snapshot;
    this.rpc = rpc;
    this.subscribe = subscribe;
    this.ptyId = null;
    this.workspaceDir = this.bubble.workspace_dir || '';
    this.alive = false;
    this.exitCode = null;
    this.lastSeqBytes = 0;
    this._destroyed = false;
    this._unsubscribe = null;
    this._resizeObserver = null;
    this._renderQueued = false;

    this.screen = new Vt100Screen({
      cols: initialCols,
      rows: initialRows,
      maxScrollback: 2000,
      onTitleChange: () => this._updateHeader(),
    });

    this._mountDom();
  }

  _mountDom() {
    this.container.innerHTML = '';

    const root = this.container.ownerDocument.createElement('div');
    root.className = 'hl-terminal-lens';
    root.dataset.bubbleId = this.bubble.bubble_id || '';

    const toolbar = this.container.ownerDocument.createElement('div');
    toolbar.className = 'hl-terminal-toolbar';

    const meta = this.container.ownerDocument.createElement('div');
    meta.className = 'hl-terminal-meta';

    this.statusDotEl = this.container.ownerDocument.createElement('span');
    this.statusDotEl.className = 'hl-dot';

    this.ptyBadgeEl = this.container.ownerDocument.createElement('span');
    this.ptyBadgeEl.className = 'hl-badge';
    this.ptyBadgeEl.append(this.statusDotEl);
    this.ptyIdTextEl = this.container.ownerDocument.createElement('span');
    this.ptyIdTextEl.textContent = 'pty:connecting…';
    this.ptyBadgeEl.append(this.ptyIdTextEl);

    this.dimsBadgeEl = this.container.ownerDocument.createElement('span');
    this.dimsBadgeEl.className = 'hl-badge';
    this.dimsBadgeEl.textContent = `${this.screen.cols}×${this.screen.rows}`;

    this.cwdEl = this.container.ownerDocument.createElement('span');
    this.cwdEl.className = 'hl-terminal-cwd';
    this.cwdEl.textContent = this.workspaceDir || '~';
    this.cwdEl.title = this.workspaceDir || '';

    this.titleEl = this.container.ownerDocument.createElement('span');
    this.titleEl.className = 'hl-terminal-title';

    meta.append(this.ptyBadgeEl, this.dimsBadgeEl, this.cwdEl, this.titleEl);

    const actions = this.container.ownerDocument.createElement('div');
    actions.className = 'hl-terminal-actions';

    this.clearBtn = this.container.ownerDocument.createElement('button');
    this.clearBtn.type = 'button';
    this.clearBtn.className = 'hl-btn';
    this.clearBtn.dataset.action = 'clear';
    this.clearBtn.textContent = 'Clear';
    this.clearBtn.addEventListener('click', () => {
      this.screen.clear();
      this._renderScreen();
      this.viewportEl.focus();
    });

    this.reconnectBtn = this.container.ownerDocument.createElement('button');
    this.reconnectBtn.type = 'button';
    this.reconnectBtn.className = 'hl-btn hl-btn-primary';
    this.reconnectBtn.dataset.action = 'reconnect';
    this.reconnectBtn.textContent = 'Reconnect';
    this.reconnectBtn.addEventListener('click', () => {
      this.connect({ forceOpen: true });
      this.viewportEl.focus();
    });

    actions.append(this.clearBtn, this.reconnectBtn);
    toolbar.append(meta, actions);

    this.viewportEl = this.container.ownerDocument.createElement('div');
    this.viewportEl.className = 'hl-terminal-viewport';
    this.viewportEl.tabIndex = 0;
    this.viewportEl.setAttribute('role', 'textbox');
    this.viewportEl.setAttribute('aria-multiline', 'true');
    this.viewportEl.setAttribute('aria-label', 'Bubble VT100 Terminal');

    this.measureEl = this.container.ownerDocument.createElement('span');
    this.measureEl.className = 'hl-terminal-measure';
    this.measureEl.textContent = 'MMMMMMMMMM';

    this.screenPreEl = this.container.ownerDocument.createElement('pre');
    this.screenPreEl.className = 'hl-terminal-screen';

    this.viewportEl.append(this.measureEl, this.screenPreEl);

    this.statusLineEl = this.container.ownerDocument.createElement('div');
    this.statusLineEl.className = 'hl-terminal-statusline';
    this.statusTextEl = this.container.ownerDocument.createElement('span');
    this.statusTextEl.textContent = 'VT100 / UTF-8 · 2,000-line scrollback';
    this.hintEl = this.container.ownerDocument.createElement('span');
    this.hintEl.textContent = 'Ctrl+C SIGINT · Ctrl+D EOF · Ctrl+L Clear · Paste enabled';
    this.statusLineEl.append(this.statusTextEl, this.hintEl);

    root.append(toolbar, this.viewportEl, this.statusLineEl);
    this.container.append(root);
    this.rootEl = root;

    this._onKeyDown = (ev) => this.handleKeyDown(ev);
    this._onPaste = (ev) => this.handlePaste(ev);
    this.viewportEl.addEventListener('keydown', this._onKeyDown);
    this.viewportEl.addEventListener('paste', this._onPaste);
    this.viewportEl.addEventListener('mousedown', () => {
      this.viewportEl.focus();
    });

    if (typeof ResizeObserver === 'function') {
      this._resizeObserver = new ResizeObserver(() => {
        this._syncViewportDimensions();
      });
      this._resizeObserver.observe(this.viewportEl);
    }

    if (typeof this.subscribe === 'function') {
      this._unsubscribe = this.subscribe((ev) => this.handleDaemonEvent(ev));
    }

    this._renderScreen();
  }

  async connect({ forceOpen = false } = {}) {
    if (this._destroyed || typeof this.rpc !== 'function') return null;

    const measured = this._measureColsRows();
    if (measured) {
      this.screen.resize(measured.cols, measured.rows);
    }

    let targetPtyId = null;
    if (!forceOpen && Array.isArray(this.snapshot?.ptys) && this.bubble?.bubble_id) {
      const existingAlive = [...this.snapshot.ptys]
        .reverse()
        .find((p) => p.bubble_id === this.bubble.bubble_id && p.alive);
      if (existingAlive) {
        targetPtyId = existingAlive.pty_id;
        this.workspaceDir = existingAlive.cwd || this.workspaceDir;
      }
    }

    this.lastSeqBytes = 0;
    this.screen.reset();
    this.screen.onTitleChange = () => this._updateHeader();

    try {
      if (!targetPtyId) {
        const opened = await this.rpc('minosd.pty.open', {
          bubble_id: this.bubble.bubble_id,
          cols: this.screen.cols,
          rows: this.screen.rows,
        });
        if (this._destroyed) return null;
        targetPtyId = opened?.pty_id ?? opened?.pty?.pty_id ?? null;
        this.workspaceDir =
          opened?.workspace_dir ?? opened?.pty?.cwd ?? this.bubble.workspace_dir ?? this.workspaceDir;
        const serverCols = opened?.cols ?? opened?.pty?.size?.cols;
        const serverRows = opened?.rows ?? opened?.pty?.size?.rows;
        if (serverCols && serverRows && !measured) {
          this.screen.resize(serverCols, serverRows);
        }
      }

      this.ptyId = targetPtyId;
      this.alive = Boolean(targetPtyId);
      this.exitCode = null;
      this._updateHeader();

      if (targetPtyId) {
        const hist = await this.rpc('minosd.pty.history', { pty_id: targetPtyId });
        if (this._destroyed) return null;
        const b64 = hist?.data_b64 || '';
        const endSeq = hist?.end_seq_bytes ?? hist?.seq_bytes ?? 0;
        if (typeof hist?.alive === 'boolean') {
          this.alive = hist.alive;
        }
        if (hist?.exit_code !== undefined && hist?.exit_code !== null) {
          this.exitCode = hist.exit_code;
        }
        if (b64) {
          this.screen.writeBase64(b64);
        }
        if (typeof endSeq === 'number' && endSeq > this.lastSeqBytes) {
          this.lastSeqBytes = endSeq;
        }
        this._updateHeader();
        this._renderScreen({ scrollToBottom: true });
      }
      return this.ptyId;
    } catch (err) {
      if (!this._destroyed) {
        this.alive = false;
        this.statusTextEl.textContent = `PTY error: ${err?.message || String(err)}`;
        this._updateHeader();
      }
      return null;
    }
  }

  handleDaemonEvent(ev) {
    if (this._destroyed || !ev || !this.ptyId) return;
    const kind = ev.type || ev.event || ev.params?.event;
    if (kind !== 'pty.output') return;

    const ptyId = ev.pty_id ?? ev.data?.pty_id ?? ev.params?.data?.pty_id;
    if (ptyId !== this.ptyId) return;

    const seqBytes = ev.seq_bytes ?? ev.data?.seq_bytes ?? ev.params?.data?.seq_bytes;
    if (typeof seqBytes === 'number' && this.lastSeqBytes > 0 && seqBytes <= this.lastSeqBytes) {
      return;
    }
    if (typeof seqBytes === 'number') {
      this.lastSeqBytes = seqBytes;
    }

    const b64 = ev.data_b64 ?? ev.data?.data_b64 ?? ev.params?.data?.data_b64;
    if (typeof b64 === 'string' && b64.length > 0) {
      this.screen.writeBase64(b64);
      this._scheduleRender();
    } else {
      const text = ev.text ?? ev.data?.text ?? ev.params?.data?.text;
      if (typeof text === 'string' && text.length > 0) {
        this.screen.write(text);
        this._scheduleRender();
      }
    }
  }

  handleKeyDown(ev) {
    const seq = encodeTerminalKeyEvent(ev);
    if (seq === null) return false;
    if (typeof ev.preventDefault === 'function') ev.preventDefault();
    if (typeof ev.stopPropagation === 'function') ev.stopPropagation();
    this.sendRawInput(seq);
    return true;
  }

  handlePaste(ev) {
    const pasted = ev?.clipboardData?.getData?.('text/plain') ?? ev?.clipboardData?.getData?.('text');
    if (!pasted) return false;
    if (typeof ev.preventDefault === 'function') ev.preventDefault();
    // Normalize CRLF/LF into CR for interactive POSIX shells
    const normalized = pasted.replace(/\r?\n/g, '\r');
    this.sendRawInput(normalized);
    return true;
  }

  async sendRawInput(textOrBytes) {
    if (this._destroyed || !this.ptyId || typeof this.rpc !== 'function') return;
    const dataB64 =
      textOrBytes instanceof Uint8Array
        ? encodeBase64Bytes(textOrBytes)
        : encodeBase64Utf8(textOrBytes);
    try {
      await this.rpc('minosd.pty.input', {
        pty_id: this.ptyId,
        data_b64: dataB64,
      });
    } catch (err) {
      if (!this._destroyed) {
        this.statusTextEl.textContent = `Input failed: ${err?.message || String(err)}`;
      }
    }
  }

  _measureColsRows() {
    if (!this.viewportEl || !this.measureEl) return null;
    const vpWidth = this.viewportEl.clientWidth;
    const vpHeight = this.viewportEl.clientHeight;
    if (!vpWidth || !vpHeight) return null;

    const mRect = this.measureEl.getBoundingClientRect?.();
    const charW = mRect && mRect.width > 0 ? mRect.width / 10 : 7.6;
    const charH = mRect && mRect.height > 0 ? mRect.height : 18;
    const availW = Math.max(80, vpWidth - 24);
    const availH = Math.max(54, vpHeight - 20);
    const cols = Math.max(20, Math.min(320, Math.floor(availW / charW)));
    const rows = Math.max(6, Math.min(140, Math.floor(availH / charH)));
    return { cols, rows };
  }

  async _syncViewportDimensions() {
    if (this._destroyed) return;
    const measured = this._measureColsRows();
    if (!measured) return;
    if (measured.cols === this.screen.cols && measured.rows === this.screen.rows) return;
    await this.resizeTerminal(measured.cols, measured.rows);
  }

  async resizeTerminal(cols, rows) {
    const nextCols = Math.max(2, Math.trunc(cols));
    const nextRows = Math.max(1, Math.trunc(rows));
    this.screen.resize(nextCols, nextRows);
    this._updateHeader();
    this._renderScreen();
    if (this.ptyId && typeof this.rpc === 'function') {
      try {
        await this.rpc('minosd.pty.resize', {
          pty_id: this.ptyId,
          cols: nextCols,
          rows: nextRows,
        });
      } catch {
        // Ignore transient resize errors while reconnecting
      }
    }
  }

  _updateHeader() {
    if (this._destroyed) return;
    this.ptyIdTextEl.textContent = this.ptyId || 'pty:offline';
    this.statusDotEl.className = this.alive ? 'hl-dot hl-dot-alive' : 'hl-dot hl-dot-dead';
    this.dimsBadgeEl.textContent = `${this.screen.cols}×${this.screen.rows}`;
    this.cwdEl.textContent = this.workspaceDir || '~';
    this.cwdEl.title = this.workspaceDir || '';
    this.titleEl.textContent = this.screen.title ? `· ${this.screen.title}` : '';
    if (this.exitCode !== null) {
      this.statusTextEl.textContent = `Process exited (${this.exitCode}) · Click Reconnect for new shell`;
    }
  }

  _scheduleRender() {
    if (this._renderQueued || this._destroyed) return;
    this._renderQueued = true;
    const flush = () => {
      this._renderQueued = false;
      if (!this._destroyed) {
        this._renderScreen({ scrollToBottom: true });
      }
    };
    if (typeof requestAnimationFrame === 'function') {
      requestAnimationFrame(flush);
    } else {
      queueMicrotask(flush);
    }
  }

  _renderScreen({ scrollToBottom = false } = {}) {
    if (this._destroyed || !this.screenPreEl) return;
    const nearBottom =
      scrollToBottom ||
      this.viewportEl.scrollHeight - this.viewportEl.scrollTop - this.viewportEl.clientHeight < 36;
    this.screenPreEl.innerHTML = this.screen.toHtml({
      includeCursor: true,
      includeScrollback: true,
    });
    if (nearBottom) {
      this.viewportEl.scrollTop = this.viewportEl.scrollHeight;
    }
  }

  focus() {
    this.viewportEl?.focus?.();
  }

  destroy() {
    if (this._destroyed) return;
    this._destroyed = true;
    if (typeof this._unsubscribe === 'function') {
      this._unsubscribe();
      this._unsubscribe = null;
    }
    if (this._resizeObserver) {
      this._resizeObserver.disconnect();
      this._resizeObserver = null;
    }
    if (this.viewportEl) {
      this.viewportEl.removeEventListener('keydown', this._onKeyDown);
      this.viewportEl.removeEventListener('paste', this._onPaste);
    }
  }
}

/**
 * Mount the `>_ Shell` VT100 Terminal Lens inside `container` and return a cleanup callback.
 */
export function renderTerminalLens({
  container,
  bubble,
  snapshot = null,
  rpc,
  subscribe = null,
  initialCols = 100,
  initialRows = 30,
}) {
  const view = new TerminalLensView({
    container,
    bubble,
    snapshot,
    rpc,
    subscribe,
    initialCols,
    initialRows,
  });
  const readyPromise = view.connect();
  const cleanup = () => view.destroy();
  cleanup.view = view;
  cleanup.ready = readyPromise;
  return cleanup;
}
