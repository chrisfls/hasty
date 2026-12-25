// Writes src/settings/icons.rs: the panel's icons as polylines on a 24x24
// grid, flattened from lucide (ISC), the icon set Handy uses.
//
//     node tools/gen_icons.mjs <path to lucide-react/dist/esm/icons>
import { readFileSync, writeFileSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const ICONS = {
  MIC: "mic", HISTORY: "history", CPU: "cpu", COG: "cog", SPARKLES: "sparkles", FLASK: "flask-conical",
  INFO: "info", ROCKET: "rocket", RESET: "rotate-ccw", REFRESH: "refresh-cw", PLAY: "play", PAUSE: "pause",
  CLOSE: "x", EYE: "eye", EYE_OFF: "eye-off", COPY: "copy", CHECK: "check", CHEVRON_DOWN: "chevron-down",
  PLUS: "plus", TRASH: "trash-2", STAR: "star", FOLDER: "folder-open", AUDIO: "file-audio", WARNING: "triangle-alert",
  CLOUD: "cloud", TERMINAL: "terminal", ASTERISK: "asterisk",
  SEARCH: "search", ARROW_DOWN: "arrow-down", LANGUAGES: "languages", LIVE: "radio",
};

const round = (n) => Math.round(n * 100) / 100;

function bezier(p0, p1, p2, p3) {
  const out = [];
  for (let i = 1; i <= 8; i++) {
    const t = i / 8, u = 1 - t;
    out.push([0, 1].map((k) => u * u * u * p0[k] + 3 * u * u * t * p1[k] + 3 * u * t * t * p2[k] + t * t * t * p3[k]));
  }
  return out;
}

// The endpoint form of an SVG arc, as points (SVG 1.1, F.6.5).
function arc([x1, y1], rx, ry, deg, large, sweep, [x2, y2]) {
  if (!rx || !ry) return [[x2, y2]];
  const phi = (deg * Math.PI) / 180, c = Math.cos(phi), s = Math.sin(phi);
  const dx = (x1 - x2) / 2, dy = (y1 - y2) / 2;
  const xp = c * dx + s * dy, yp = -s * dx + c * dy;
  const l = (xp / rx) ** 2 + (yp / ry) ** 2;
  if (l > 1) { rx *= Math.sqrt(l); ry *= Math.sqrt(l); }
  const den = (rx * yp) ** 2 + (ry * xp) ** 2;
  const k = (large === sweep ? -1 : 1) * Math.sqrt(Math.max(0, ((rx * ry) ** 2 - den) / den));
  const cxp = (k * rx * yp) / ry, cyp = (-k * ry * xp) / rx;
  const cx = c * cxp - s * cyp + (x1 + x2) / 2, cy = s * cxp + c * cyp + (y1 + y2) / 2;
  const a = Math.atan2((yp - cyp) / ry, (xp - cxp) / rx);
  let d = Math.atan2((-yp - cyp) / ry, (-xp - cxp) / rx) - a;
  if (sweep && d < 0) d += 2 * Math.PI;
  if (!sweep && d > 0) d -= 2 * Math.PI;
  const n = Math.max(2, Math.ceil(Math.abs(d) / (Math.PI / 10)));
  const out = [];
  for (let i = 1; i < n; i++) {
    const t = a + (d * i) / n;
    out.push([cx + rx * Math.cos(t) * c - ry * Math.sin(t) * s, cy + rx * Math.cos(t) * s + ry * Math.sin(t) * c]);
  }
  return [...out, [x2, y2]];
}

function path(d) {
  const tokens = d.match(/[a-zA-Z]|-?(?:\d+\.?\d*|\.\d+)(?:e-?\d+)?/g);
  const lines = [];
  let i = 0, cmd = "", p = [0, 0], start = [0, 0], ctrl = null, line = null;
  // Arc flags may be written with no space after them, as in "0 012 2".
  const num = () => parseFloat(tokens[i++]);
  const flag = () => {
    const t = tokens[i];
    if (t.length > 1) { tokens[i] = t.slice(1); return +t[0]; }
    i++;
    return +t;
  };
  while (i < tokens.length) {
    if (/[a-zA-Z]/.test(tokens[i])) cmd = tokens[i++];
    const rel = cmd === cmd.toLowerCase(), at = () => { const x = num(), y = num(); return rel ? [p[0] + x, p[1] + y] : [x, y]; };
    const was = ctrl;
    ctrl = null;
    switch (cmd.toUpperCase()) {
      case "M": p = at(); start = p; line = [p]; lines.push(line); cmd = rel ? "l" : "L"; break;
      case "L": p = at(); line.push(p); break;
      case "H": { const x = num(); p = [rel ? p[0] + x : x, p[1]]; line.push(p); break; }
      case "V": { const y = num(); p = [p[0], rel ? p[1] + y : y]; line.push(p); break; }
      case "C": { const a = at(), b = at(), e = at(); line.push(...bezier(p, a, b, e)); ctrl = b; p = e; break; }
      case "S": { const a = was ? [2 * p[0] - was[0], 2 * p[1] - was[1]] : p, b = at(), e = at(); line.push(...bezier(p, a, b, e)); ctrl = b; p = e; break; }
      case "A": { const rx = num(), ry = num(), r = num(), l = flag(), s = flag(), e = at(); line.push(...arc(p, rx, ry, r, l, s, e)); p = e; break; }
      case "Z": line.push(start); p = start; line = [p]; break;
      default: throw new Error(`path command ${cmd}`);
    }
  }
  return lines;
}

const circle = (cx, cy, r) => path(`M${cx - r} ${cy}A${r} ${r} 0 1 1 ${cx + r} ${cy}A${r} ${r} 0 1 1 ${cx - r} ${cy}`);

function shape([tag, a]) {
  const n = (k) => parseFloat(a[k] ?? 0);
  switch (tag) {
    case "path": return path(a.d);
    case "circle": return circle(n("cx"), n("cy"), n("r"));
    case "line": return [[[n("x1"), n("y1")], [n("x2"), n("y2")]]];
    case "rect": {
      const x = n("x"), y = n("y"), w = n("width"), h = n("height"), r = n("rx") || n("ry");
      const c = (e) => (r ? `a${r} ${r} 0 0 1 ${e}` : "");
      return path(`M${x + r} ${y}h${w - 2 * r}${c(`${r} ${r}`)}v${h - 2 * r}${c(`${-r} ${r}`)}h${-(w - 2 * r)}${c(`${-r} ${-r}`)}v${-(h - 2 * r)}${c(`${r} ${-r}`)}`);
    }
    case "polygon": case "polyline": {
      const v = a.points.trim().split(/[\s,]+/).map(Number), pts = [];
      for (let i = 0; i < v.length; i += 2) pts.push([v[i], v[i + 1]]);
      return [tag === "polygon" ? [...pts, pts[0]] : pts];
    }
    default: throw new Error(`element ${tag}`);
  }
}

const dir = process.argv[2];
let out = `//! Generated by tools/gen_icons.mjs from lucide (https://lucide.dev), the icon
//! set Handy uses: polylines on a 24x24 grid. Edit the tool, not this file.
//!
//! ISC License. Copyright (c) for portions of Lucide are held by Cole Bemis
//! 2013-2022 as part of Feather (MIT). All other copyright (c) for Lucide are
//! held by Lucide Contributors 2022. Permission to use, copy, modify, and/or
//! distribute this software for any purpose with or without fee is hereby
//! granted, provided that the above copyright notice and this permission
//! notice appear in all copies.

/// Lines to draw, as points of a 24x24 square.
pub type Icon = &'static [&'static [(f32, f32)]];

`;
for (const [name, file] of Object.entries(ICONS)) {
  let src = readFileSync(join(dir, `${file}.js`), "utf8");
  const alias = src.match(/from '\.\/([\w-]+)\.js'/);
  if (alias) src = readFileSync(join(dir, `${alias[1]}.js`), "utf8");
  const node = src.match(/const __iconNode = (\[[\s\S]*?\]);\nconst /)[1];
  const lines = Function(`return ${node}`)().flatMap(shape).filter((l) => l.length > 1);
  const f = (v) => { const r = round(v); return Number.isInteger(r) ? `${r}.0` : `${r}`; };
  out += `pub const ${name}: Icon = &[\n${lines.map((l) => `    &[${l.map((p) => `(${f(p[0])}, ${f(p[1])})`).join(", ")}],`).join("\n")}\n];\n`;
}
writeFileSync(join(dirname(dirname(fileURLToPath(import.meta.url))), "src", "settings", "icons.rs"), out);
