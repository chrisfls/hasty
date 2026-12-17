"""Builds assets/i18n/<code>.json, the UI translations hasty embeds.

hasty looks strings up by their English text. For every string literal in
src/, this finds the translation in Handy's locales (MIT), by matching the
English text or through tools/i18n_map.txt, then adds hasty's own strings
from tools/i18n_extra.json. Only strings hasty uses are kept.

    python tools/gen_i18n.py <path to Handy's src/i18n/locales>
"""
import json, os, re, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CODES = ["zh", "zh-TW", "es", "fr", "de", "ja", "ko", "vi", "pl", "it", "ru", "uk", "pt", "cs", "tr",
         "ar", "he", "sv", "bg", "nl", "ne", "hi", "da", "ca", "id", "th", "hu", "hy"]


def flat(d, prefix=""):
    out = {}
    for k, v in d.items():
        key = f"{prefix}{k}"
        if isinstance(v, dict):
            out.update(flat(v, key + "."))
        elif isinstance(v, str):
            out[key] = v
    return out


def norm(s):
    s = s.strip().lower().replace("handy", "hasty").replace("…", "...")
    return s.rstrip(".:").strip()


def literals():
    found = set()
    lit = re.compile(r'"((?:[^"\\]|\\.)*)"')
    for name in os.listdir(os.path.join(ROOT, "src")):
        if not name.endswith(".rs"):
            continue
        text = open(os.path.join(ROOT, "src", name), encoding="utf-8").read()
        for m in lit.finditer(text):
            s = m.group(1).replace('\\"', '"').replace("\\n", "\n").replace("\\\\", "\\")
            if re.search(r"[A-Za-z]{2}", s) and len(s) < 400:
                found.add(s)
    return found


def fix(translation, handy_en, literal):
    t = translation.replace("Handy", "hasty")
    # hasty drops the final period Handy writes on some labels.
    if not literal.rstrip().endswith((".", "…", ":")) and handy_en.rstrip().endswith("."):
        t = t.rstrip().rstrip(".。．")
    return t


def main():
    locales = sys.argv[1]
    en = flat(json.load(open(os.path.join(locales, "en", "translation.json"), encoding="utf-8")))
    by_text = {}
    for k, v in en.items():
        by_text.setdefault(norm(v), k)
    mapping = {}
    for line in open(os.path.join(ROOT, "tools", "i18n_map.txt"), encoding="utf-8"):
        line = line.rstrip("\n")
        if " => " in line and not line.startswith("#"):
            a, b = line.split(" => ", 1)
            mapping[a] = b.strip()
    extra = json.load(open(os.path.join(ROOT, "tools", "i18n_extra.json"), encoding="utf-8"))
    used = literals()
    keys = {}
    for s in used:
        k = mapping.get(s) or by_text.get(norm(s))
        if k:
            keys[s] = k
    missing = sorted(s for s in used if s not in keys and s not in extra)
    os.makedirs(os.path.join(ROOT, "assets", "i18n"), exist_ok=True)
    for code in CODES:
        loc = flat(json.load(open(os.path.join(locales, code, "translation.json"), encoding="utf-8")))
        table = {}
        for s, k in sorted(keys.items()):
            if k in loc and loc[k] != en.get(k):
                table[s] = fix(loc[k], en[k], s)
        for s, tr in extra.items():
            if code in tr:
                table[s] = tr[code]
        with open(os.path.join(ROOT, "assets", "i18n", f"{code}.json"), "w", encoding="utf-8") as f:
            json.dump(table, f, ensure_ascii=False, separators=(",", ":"), sort_keys=True)
    with open(os.path.join(ROOT, "target", "i18n_untranslated.txt"), "w", encoding="utf-8") as f:
        f.write("\n".join(missing))
    print(f"{len(keys)} from Handy, {len(extra)} hasty strings, {len(missing)} literals untranslated (target/i18n_untranslated.txt)")


main()
