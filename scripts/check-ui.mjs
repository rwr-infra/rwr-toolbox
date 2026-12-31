import fs from 'node:fs';
import path from 'node:path';

const ROOT = process.cwd();
const APP_DIR = path.join(ROOT, 'src', 'app');
const SRC_DIR = path.join(ROOT, 'src');
const ICONS_FILE = path.join(APP_DIR, 'shared', 'icons', 'index.ts');
const EN_FILE = path.join(SRC_DIR, 'assets', 'i18n', 'en.json');
const ZH_FILE = path.join(SRC_DIR, 'assets', 'i18n', 'zh.json');

function walkFiles(dir, predicate, out = []) {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
        const full = path.join(dir, entry.name);
        if (entry.isDirectory()) {
            walkFiles(full, predicate, out);
        } else if (predicate(full)) {
            out.push(full);
        }
    }
    return out;
}

function rel(file) {
    return path.relative(ROOT, file).replace(/\\/g, '/');
}

function stripComments(source) {
    return source
        .replace(/\/\*[\s\S]*?\*\//g, '')
        .replace(/(^|[^:])\/\/.*$/gm, '$1');
}

function parseIconNamesFromCall(args) {
    const out = [];
    const nameMatch = args.match(/^\s*['"]([^'"]+)['"]/);
    if (nameMatch) out.push(nameMatch[1]);
    const commaAfterName = args.indexOf(',');
    if (commaAfterName !== -1) {
        let bDepth = 0;
        let bPos = commaAfterName + 1;
        let bQuote = null;
        let seenNodeArray = false;
        while (bPos < args.length) {
            const ch = args[bPos];
            if (bQuote) {
                if (ch === '\\') bPos += 1;
                else if (ch === bQuote) bQuote = null;
            } else if (ch === "'" || ch === '"') {
                bQuote = ch;
            } else if (ch === '[') {
                bDepth += 1;
                seenNodeArray = true;
            } else if (ch === ']') {
                bDepth -= 1;
                if (seenNodeArray && bDepth === 0) {
                    const rest = args.slice(bPos + 1);
                    const aliasStart = rest.indexOf('[');
                    const aliasEnd = rest.indexOf(']');
                    if (aliasStart !== -1 && aliasEnd > aliasStart) {
                        for (const m of rest
                            .slice(aliasStart + 1, aliasEnd)
                            .matchAll(/['"]([^'"]+)['"]/g)) {
                            out.push(m[1]);
                        }
                    }
                    break;
                }
            }
            bPos += 1;
        }
    }
    return out;
}

function extractBalanced(src, openIdx, openCh, closeCh) {
    let depth = 1;
    let pos = openIdx + 1;
    let quote = null;
    while (pos < src.length && depth > 0) {
        const ch = src[pos];
        if (quote) {
            if (ch === '\\') pos += 1;
            else if (ch === quote) quote = null;
        } else if (ch === "'" || ch === '"' || ch === '`') {
            quote = ch;
        } else if (ch === openCh) {
            depth += 1;
        } else if (ch === closeCh) {
            depth -= 1;
        }
        pos += 1;
    }
    return src.slice(openIdx + 1, pos - 1);
}

function collectRegisteredIcons() {
    const content = stripComments(fs.readFileSync(ICONS_FILE, 'utf8'));
    // Resolve top-level `const NAME = lucideLegacyIcon(...)` bindings first.
    const constIcons = new Map();
    const constRegex =
        /\bconst\s+([A-Za-z_][A-Za-z0-9_]*)\s*=\s*lucideLegacyIcon\(/g;
    for (const m of content.matchAll(constRegex)) {
        const openIdx = m.index + m[0].length - 1;
        constIcons.set(
            m[1],
            parseIconNamesFromCall(extractBalanced(content, openIdx, '(', ')')),
        );
    }

    // Only count icons actually exported inside `export const APP_ICONS`.
    const appIconsMatch = content.match(
        /export\s+const\s+APP_ICONS[^=]*=\s*\[/,
    );
    if (!appIconsMatch) {
        fail(
            ICONS_FILE,
            1,
            'unregistered-lucide-icon',
            'Could not find exported APP_ICONS array',
        );
        return new Set();
    }
    const arrayOpen = appIconsMatch.index + appIconsMatch[0].length - 1;
    const arrayBody = extractBalanced(content, arrayOpen, '[', ']');
    const names = new Set();
    const marker = 'lucideLegacyIcon(';
    let idx = 0;
    while ((idx = arrayBody.indexOf(marker, idx)) !== -1) {
        const openIdx = idx + marker.length - 1;
        const args = extractBalanced(arrayBody, openIdx, '(', ')');
        for (const n of parseIconNamesFromCall(args)) names.add(n);
        idx = openIdx + args.length + 2;
    }
    // Resolve direct identifier references (e.g. GITHUB_ICON) in APP_ICONS.
    for (const [ident, iconNames] of constIcons.entries()) {
        if (new RegExp(`\\b${ident}\\b`).test(arrayBody)) {
            for (const n of iconNames) names.add(n);
        }
    }
    return names;
}

function flattenJson(obj, prefix = '', out = new Map()) {
    for (const [key, value] of Object.entries(obj)) {
        const next = prefix ? `${prefix}.${key}` : key;
        if (value && typeof value === 'object' && !Array.isArray(value)) {
            flattenJson(value, next, out);
        } else {
            out.set(next, String(value));
        }
    }
    return out;
}

function extractPlaceholders(text) {
    const vars = new Set();
    for (const m of text.matchAll(/\{\{\s*([^}\s]+)\s*\}\}/g)) {
        vars.add(m[1]);
    }
    return [...vars].sort();
}

const violations = [];
function fail(file, line, rule, snippet) {
    violations.push({
        file: rel(file),
        line,
        rule,
        snippet: snippet.trim().slice(0, 140),
    });
}

const registeredIcons = collectRegisteredIcons();

const lineRules = [
    {
        name: 'arbitrary-font-size',
        scope: 'app',
        exts: ['.html', '.ts', '.css'],
        regex: /text-\[[0-9.]+(px|rem|em)\]/,
    },
    {
        name: 'daisyui-v4-class',
        scope: 'app',
        exts: ['.html', '.ts'],
        regex: /\b(label-text|input-bordered|select-bordered|textarea-bordered|form-control|card-compact|tabs-boxed|stats-sm|timeline-sm)\b/,
    },
    {
        name: 'tailwind-palette-color',
        scope: 'app',
        exts: ['.html', '.ts', '.css'],
        regex: /\b(bg|text|border(?:-[trblxyse])?|outline|decoration|accent|caret|shadow|fill|stroke|ring|divide|from|to|via|placeholder)-(slate|gray|zinc|neutral|stone|red|orange|amber|yellow|lime|green|emerald|teal|cyan|sky|blue|indigo|violet|purple|fuchsia|pink|rose)-(50|950|[1-9]00)\b/,
    },
    {
        name: 'bare-active-class',
        scope: 'app',
        exts: ['.html', '.ts'],
        regex: /\[class\.active\]|\bclass="([^"]*\s)?active(\s[^"]*)?"/,
    },
    {
        name: 'daisyui-v4-var',
        scope: 'src',
        exts: ['.html', '.ts', '.css'],
        regex: /var\(--b[123]\)|var\(--bc\)|var\(--p\)|--rounded-box/,
    },
    {
        name: 'hand-written-svg',
        scope: 'app',
        exts: ['.html', '.ts'],
        regex: /<(path|circle|rect|line|polyline|polygon|ellipse|g|defs|mask|clipPath)([ >/])/,
    },
    {
        name: 'opacity-utility',
        scope: 'app',
        exts: ['.html', '.ts', '.css'],
        skipSpec: true,
        regex: /\bopacity-(?:[0-9]+|\[[0-9.]+%?\])\b/,
    },
    {
        name: 'low-contrast-alpha-text',
        scope: 'app',
        exts: ['.html', '.ts'],
        skipSpec: true,
        regex: /\btext-base-content\/(?:40|50)\b/,
    },
    {
        name: 'hardcoded-color-literal',
        scope: 'app',
        exts: ['.html', '.ts', '.css'],
        skipSpec: true,
        regex: /(?<![&\w])#[0-9a-fA-F]{3,8}\b|\b(?:rgba?|hsla?|oklch)\(/,
    },
];

const srcFiles = walkFiles(SRC_DIR, (f) => {
    const ext = path.extname(f);
    return ext === '.html' || ext === '.ts' || ext === '.css';
});

for (const file of srcFiles) {
    const ext = path.extname(file);
    const inApp = file.startsWith(APP_DIR + path.sep);
    const isSpec = file.endsWith('.spec.ts');
    const content = fs.readFileSync(file, 'utf8');
    const lines = content.split(/\r?\n/);

    for (const rule of lineRules) {
        if (rule.scope === 'app' && !inApp) continue;
        if (!rule.exts.includes(ext)) continue;
        if (rule.skipSpec && isSpec) continue;

        for (let i = 0; i < lines.length; i++) {
            const line = lines[i];
            if (
                rule.name === 'hardcoded-color-literal' &&
                /^\s*(\/\/|\/\*|\*)/.test(line)
            ) {
                continue;
            }
            if (rule.regex.test(line)) {
                fail(file, i + 1, rule.name, line);
            }
        }
    }

    if (inApp && !isSpec && (ext === '.html' || ext === '.ts')) {
        // uppercase requires tracking-* on the same line (ignore comments & JS strings outside class lists)
        for (let i = 0; i < lines.length; i++) {
            const line = lines[i];
            if (
                /\buppercase\b/.test(line) &&
                !/\btracking-/.test(line) &&
                (ext === '.html' || /class(Name)?\s*=|['"][^'"]*\buppercase\b/.test(line)) &&
                !/^\s*(\/\/|\/\*|\*)/.test(line) &&
                !/toUpperCase/.test(line)
            ) {
                fail(file, i + 1, 'uppercase-no-tracking', line);
            }
        }

        // Unconditional bg-input-surface on a btn paired with semantic btn-* overrides daisyUI's background in @layer utilities while leaving btn-fg inverted.
        const preserveLines = (s) => s.replace(/[^\r\n]/g, ' ');
        // Mask TS comments while leaving string and template-literal contents intact
        // so protocol-relative URLs (e.g. href="//docs.example") are never stripped.
        const maskTsComments = (src) => {
            const out = src.split('');
            const blank = (from, to) => {
                for (let k = from; k < to; k++) {
                    if (out[k] !== '\r' && out[k] !== '\n') out[k] = ' ';
                }
            };
            const stack = []; // 'code' | 'template' | { braceDepth }
            let i = 0;
            while (i < src.length) {
                const top = stack[stack.length - 1];
                const ch = src[i];
                const next = src[i + 1];
                if (top === 'template') {
                    if (ch === '\\') {
                        i += 2;
                        continue;
                    }
                    if (ch === '`') {
                        stack.pop();
                        i += 1;
                        continue;
                    }
                    if (ch === '$' && next === '{') {
                        stack.push({ braceDepth: 0 });
                        i += 2;
                        continue;
                    }
                    i += 1;
                    continue;
                }
                if (ch === "'" || ch === '"') {
                    const q = ch;
                    i += 1;
                    while (i < src.length) {
                        if (src[i] === '\\') {
                            i += 2;
                            continue;
                        }
                        if (src[i] === q) {
                            i += 1;
                            break;
                        }
                        i += 1;
                    }
                    continue;
                }
                if (ch === '`') {
                    stack.push('template');
                    i += 1;
                    continue;
                }
                if (ch === '/' && next === '/') {
                    const start = i;
                    while (i < src.length && src[i] !== '\n') i += 1;
                    blank(start, i);
                    continue;
                }
                if (ch === '/' && next === '*') {
                    const start = i;
                    i += 2;
                    while (i < src.length && !(src[i] === '*' && src[i + 1] === '/')) {
                        i += 1;
                    }
                    i = Math.min(src.length, i + 2);
                    blank(start, i);
                    continue;
                }
                if (typeof top === 'object' && top !== null) {
                    if (ch === '{') top.braceDepth += 1;
                    else if (ch === '}') {
                        if (top.braceDepth === 0) stack.pop();
                        else top.braceDepth -= 1;
                    }
                }
                i += 1;
            }
            return out.join('');
        };
        const getStaticClassAndDynamicBtns = (tag) => {
            const ws = tag.search(/\s/);
            let i = ws === -1 ? tag.length : ws;
            const end = tag.length - 1;
            let staticClass = null;
            let hasDynamicSemanticBtn = false;
            while (i < end) {
                while (i < end && /\s/.test(tag[i])) i += 1;
                if (i >= end || tag[i] === '/') break;
                const nameStart = i;
                while (i < end && !/[\s=/>]/.test(tag[i])) i += 1;
                const name = tag.slice(nameStart, i);
                while (i < end && /\s/.test(tag[i])) i += 1;
                if (
                    /^\[class\.btn-(primary|secondary|accent|info|success|warning|error)\]$/.test(
                        name,
                    )
                ) {
                    hasDynamicSemanticBtn = true;
                }
                let val = '';
                if (tag[i] === '=') {
                    i += 1;
                    while (i < end && /\s/.test(tag[i])) i += 1;
                    if (tag[i] === '"' || tag[i] === "'") {
                        const q = tag[i++];
                        const vStart = i;
                        while (i < end && tag[i] !== q) i += 1;
                        val = tag.slice(vStart, i);
                        if (tag[i] === q) i += 1;
                    } else {
                        const vStart = i;
                        while (i < end && !/[\s>]/.test(tag[i])) i += 1;
                        val = tag.slice(vStart, i);
                    }
                }
                if (name === 'class') staticClass = val;
            }
            return { staticClass, hasDynamicSemanticBtn };
        };
        const scannableMarkup = (
            ext === '.ts' ? maskTsComments(content) : content
        ).replace(/<!--[\s\S]*?-->/g, preserveLines);
        const semanticBtnTokens = new Set([
            'btn-primary',
            'btn-secondary',
            'btn-accent',
            'btn-info',
            'btn-success',
            'btn-warning',
            'btn-error',
        ]);
        for (const tagMatch of scannableMarkup.matchAll(
            /<(button|a)\b(?:[^"'<>]|"[^"]*"|'[^']*')*>/g,
        )) {
            const tag = tagMatch[0];
            const { staticClass, hasDynamicSemanticBtn } =
                getStaticClassAndDynamicBtns(tag);
            if (staticClass === null) continue;
            const tokens = new Set(staticClass.split(/\s+/).filter(Boolean));
            if (!tokens.has('bg-input-surface')) continue;
            const hasStaticSemanticBtn = [...semanticBtnTokens].some((t) =>
                tokens.has(t),
            );
            if (hasStaticSemanticBtn || hasDynamicSemanticBtn) {
                const lineNum = content
                    .slice(0, tagMatch.index)
                    .split(/\r?\n/).length;
                fail(
                    file,
                    lineNum,
                    'btn-surface-override',
                    tag.replace(/\s+/g, ' '),
                );
            }
        }

        // Static lucideIcon="name" must exist in src/app/shared/icons/index.ts
        for (let i = 0; i < lines.length; i++) {
            const line = lines[i];
            for (const m of line.matchAll(
                /(?<!\[)lucideIcon\s*=\s*["']([^"']+)["']/g,
            )) {
                const iconName = m[1];
                if (!registeredIcons.has(iconName)) {
                    fail(
                        file,
                        i + 1,
                        'unregistered-lucide-icon',
                        `lucideIcon="${iconName}" is not registered in src/app/shared/icons/index.ts`,
                    );
                }
            }
        }
    }
}

// i18n key and placeholder parity check
const enMap = flattenJson(JSON.parse(fs.readFileSync(EN_FILE, 'utf8')));
const zhMap = flattenJson(JSON.parse(fs.readFileSync(ZH_FILE, 'utf8')));

for (const key of enMap.keys()) {
    if (!zhMap.has(key)) {
        fail(ZH_FILE, 1, 'i18n-missing-key', `Missing key in zh.json: ${key}`);
    }
}
for (const key of zhMap.keys()) {
    if (!enMap.has(key)) {
        fail(EN_FILE, 1, 'i18n-missing-key', `Missing key in en.json: ${key}`);
    }
}
for (const [key, enVal] of enMap.entries()) {
    if (!zhMap.has(key)) continue;
    const enVars = extractPlaceholders(enVal).join(',');
    const zhVars = extractPlaceholders(zhMap.get(key)).join(',');
    if (enVars !== zhVars) {
        fail(
            EN_FILE,
            1,
            'i18n-placeholder-mismatch',
            `${key}: en=[${enVars}] vs zh=[${zhVars}]`,
        );
    }
}

// Automated WCAG 2.1 / 1.4.11 contrast & sRGB gamut checks on src/styles.css themes
const STYLES_FILE = path.join(SRC_DIR, 'styles.css');
function parseOklch(raw) {
    const m = raw.match(
        /oklch\(\s*([0-9.]+)(%?)\s+([0-9.]+)\s+([0-9.]+)\s*\)/,
    );
    if (!m) return null;
    const L = m[2] === '%' ? Number(m[1]) / 100 : Number(m[1]);
    return { L, C: Number(m[3]), h: Number(m[4]) };
}
function oklchToSrgb({ L, C, h: hDeg }) {
    const h = (hDeg * Math.PI) / 180;
    const a = C * Math.cos(h);
    const b = C * Math.sin(h);
    const l_ = L + 0.3963377774 * a + 0.2158037573 * b;
    const m_ = L - 0.1055613458 * a - 0.0638541728 * b;
    const s_ = L - 0.0894841775 * a - 1.291485548 * b;
    const l = l_ ** 3;
    const m = m_ ** 3;
    const s = s_ ** 3;
    const lr = 4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s;
    const lg = -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s;
    const lb = -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s;
    const inGamut =
        lr >= -1e-6 &&
        lr <= 1 + 1e-6 &&
        lg >= -1e-6 &&
        lg <= 1 + 1e-6 &&
        lb >= -1e-6 &&
        lb <= 1 + 1e-6;
    const enc = (c) => {
        const x = Math.min(1, Math.max(0, c));
        return x <= 0.0031308 ? 12.92 * x : 1.055 * x ** (1 / 2.4) - 0.055;
    };
    return { r: enc(lr), g: enc(lg), b: enc(lb), inGamut };
}
function srgbLin(c) {
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
}
function relLum(rgb) {
    return 0.2126 * srgbLin(rgb.r) + 0.7152 * srgbLin(rgb.g) + 0.0722 * srgbLin(rgb.b);
}
function contrastRatio(a, b) {
    const l1 = relLum(a);
    const l2 = relLum(b);
    return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}
function alphaBlend(fg, bg, alpha) {
    return {
        r: fg.r * alpha + bg.r * (1 - alpha),
        g: fg.g * alpha + bg.g * (1 - alpha),
        b: fg.b * alpha + bg.b * (1 - alpha),
    };
}
function parseColorMixAlpha(body, varName) {
    const re = new RegExp(
        `${varName}:\\s*color-mix\\([\\s\\S]*?([0-9.]+)%`,
    );
    const m = body.match(re);
    return m ? Number(m[1]) / 100 : null;
}

const stylesContent = fs.readFileSync(STYLES_FILE, 'utf8');
const themeBlocks = [];
const themeMarker = /@plugin\s+['"]daisyui\/theme['"]\s*\{/g;
for (const m of stylesContent.matchAll(themeMarker)) {
    const openIdx = m.index + m[0].length - 1;
    themeBlocks.push(extractBalanced(stylesContent, openIdx, '{', '}'));
}
const seenThemes = new Set();
const softHoverAmber = parseColorMixAlpha(
    stylesContent.slice(stylesContent.indexOf('.btn-amber:hover')),
    '--btn-bg',
);
const softHoverDanger = parseColorMixAlpha(
    stylesContent.slice(stylesContent.indexOf('.btn-danger:hover')),
    '--btn-bg',
);
const roleTintVar = {
    primary: '--primary-tint',
    success: '--success-tint',
    warning: '--amber-tint',
    info: '--info-tint',
    error: '--danger-tint',
};
let checkedContrastPairs = 0;
for (const body of themeBlocks) {
    const nameMatch = body.match(/name:\s*['"]([^'"]+)['"]/);
    const themeName = nameMatch ? nameMatch[1] : 'unknown';
    seenThemes.add(themeName);
    const tokens = new Map();
    for (const line of body.matchAll(/(--[a-z0-9-]+):\s*(oklch\([^;]+\));/g)) {
        // Translucent backdrop/scrim tokens (`oklch(... / alpha)`) are intentionally composited over unknown content.
        if (line[2].includes('/')) continue;
        const parsed = parseOklch(line[2]);
        if (!parsed) {
            fail(STYLES_FILE, 1, 'theme-parse-error', `${themeName} ${line[1]} failed to parse: ${line[2]}`);
            continue;
        }
        const rgb = oklchToSrgb(parsed);
        tokens.set(line[1], rgb);
        if (!rgb.inGamut) {
            fail(
                STYLES_FILE,
                1,
                'theme-out-of-gamut',
                `${themeName} ${line[1]} exceeds sRGB gamut: ${line[2]}`,
            );
        }
    }
    const requireToken = (key) => {
        const val = tokens.get(key);
        if (!val) {
            fail(STYLES_FILE, 1, 'theme-missing-token', `${themeName} missing required OKLCH token ${key}`);
        }
        return val;
    };
    const surfaces = [
        '--color-base-100',
        '--color-base-200',
        '--color-base-300',
        '--bg-elevated',
        '--bg-hover',
        '--bg-active',
        '--bg-input',
    ];
    const content = requireToken('--color-base-content');
    const muted = requireToken('--text-muted');
    const borderControl = requireToken('--border-control');
    for (const s of surfaces) {
        const bg = requireToken(s);
        if (!bg) continue;
        if (content) {
            checkedContrastPairs += 2;
            const r100 = contrastRatio(content, bg);
            if (r100 < 4.5) {
                fail(STYLES_FILE, 1, 'theme-contrast-aa', `${themeName} base-content on ${s}: ${r100.toFixed(2)}:1 < 4.5:1`);
            }
            const r70 = contrastRatio(alphaBlend(content, bg, 0.7), bg);
            if (r70 < 4.5) {
                fail(STYLES_FILE, 1, 'theme-contrast-aa', `${themeName} base-content/70 on ${s}: ${r70.toFixed(2)}:1 < 4.5:1`);
            }
        }
        if (muted) {
            checkedContrastPairs += 1;
            const rm = contrastRatio(muted, bg);
            if (rm < 4.5) {
                fail(STYLES_FILE, 1, 'theme-contrast-aa', `${themeName} --text-muted on ${s}: ${rm.toFixed(2)}:1 < 4.5:1`);
            }
        }
    }
    for (const s of ['--color-base-100', '--color-base-200', '--bg-elevated']) {
        const bg = tokens.get(s);
        if (borderControl && bg) {
            checkedContrastPairs += 1;
            const rb = contrastRatio(borderControl, bg);
            if (rb < 3.0) {
                fail(STYLES_FILE, 1, 'theme-border-contrast', `${themeName} --border-control on ${s}: ${rb.toFixed(2)}:1 < 3.0:1`);
            }
        }
    }
    const base100 = tokens.get('--color-base-100');
    const base300 = tokens.get('--color-base-300');
    const hover = tokens.get('--bg-hover');
    for (const [role, fgName] of [
        ['primary', '--primary-fg'],
        ['success', '--success-fg'],
        ['warning', '--warning-fg'],
        ['info', '--info-fg'],
        ['error', '--error-fg'],
    ]) {
        const solidBg = requireToken(`--color-${role}`);
        const solidFg = requireToken(`--color-${role}-content`);
        const tintFg = requireToken(fgName);
        const tintRestAlpha = parseColorMixAlpha(body, roleTintVar[role]);
        if (tintRestAlpha === null) {
            fail(STYLES_FILE, 1, 'theme-missing-token', `${themeName} missing color-mix percentage for ${roleTintVar[role]}`);
        }
        if (!solidBg || !base100 || !hover) continue;
        checkedContrastPairs += 1;
        const onBase = contrastRatio(solidBg, base100);
        if (onBase < 4.5) {
            fail(STYLES_FILE, 1, 'theme-contrast-aa', `${themeName} --color-${role} on base-100: ${onBase.toFixed(2)}:1 < 4.5:1`);
        }
        if (solidFg) {
            checkedContrastPairs += 1;
            const onSolid = contrastRatio(solidFg, solidBg);
            if (onSolid < 4.5) {
                fail(STYLES_FILE, 1, 'theme-contrast-aa', `${themeName} --color-${role}-content on solid: ${onSolid.toFixed(2)}:1 < 4.5:1`);
            }
        }
        if (tintFg && tintRestAlpha !== null) {
            checkedContrastPairs += 1;
            const rRest = contrastRatio(tintFg, alphaBlend(solidBg, base100, tintRestAlpha));
            if (rRest < 4.5) {
                fail(STYLES_FILE, 1, 'theme-contrast-aa', `${themeName} ${fgName} on resting tint: ${rRest.toFixed(2)}:1 < 4.5:1`);
            }
            const hoverAlpha =
                role === 'warning'
                    ? (softHoverAmber ?? 0.22)
                    : role === 'error'
                      ? (softHoverDanger ?? 0.22)
                      : 0.22;
            checkedContrastPairs += 1;
            const rHover = contrastRatio(tintFg, alphaBlend(solidBg, hover, hoverAlpha));
            if (rHover < 4.5) {
                fail(STYLES_FILE, 1, 'theme-contrast-aa', `${themeName} ${fgName} on hover tint (${Math.round(hoverAlpha * 100)}%): ${rHover.toFixed(2)}:1 < 4.5:1`);
            }
            // Update-chip sits inside status bar (base-300).
            if ((role === 'warning' || role === 'error') && base300) {
                checkedContrastPairs += 1;
                const rChip = contrastRatio(tintFg, alphaBlend(solidBg, base300, tintRestAlpha));
                if (rChip < 4.5) {
                    fail(STYLES_FILE, 1, 'theme-contrast-aa', `${themeName} update-chip ${fgName} on base-300 tint: ${rChip.toFixed(2)}:1 < 4.5:1`);
                }
            }
        }
    }
    const sec = requireToken('--color-secondary');
    const secFg = requireToken('--color-secondary-content');
    if (sec && secFg && base100) {
        checkedContrastPairs += 2;
        if (contrastRatio(sec, base100) < 4.5) {
            fail(STYLES_FILE, 1, 'theme-contrast-aa', `${themeName} --color-secondary on base-100 < 4.5:1`);
        }
        if (contrastRatio(secFg, sec) < 4.5) {
            fail(STYLES_FILE, 1, 'theme-contrast-aa', `${themeName} --color-secondary-content on solid < 4.5:1`);
        }
    }
}
for (const expected of ['light', 'dark']) {
    if (!seenThemes.has(expected)) {
        fail(STYLES_FILE, 1, 'theme-missing-block', `Missing required daisyUI theme block: ${expected}`);
    }
}

if (violations.length > 0) {
    console.error(`UI check failed with ${violations.length} violation(s):`);
    for (const v of violations) {
        console.error(`  ${v.file}:${v.line} [${v.rule}] ${v.snippet}`);
    }
    process.exit(1);
}

console.log(
    `UI check passed: ${srcFiles.length} files, ${registeredIcons.size} registered icons, ${enMap.size} i18n keys, ${checkedContrastPairs} contrast pairs, 0 violations.`,
);
