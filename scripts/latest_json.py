"""Fabrique latest.json (mises à jour de l'appli) et notes.md (page GitHub) pour la version en cours.

Les nouveautés viennent de src/changelog.json ; leurs traductions de src/i18n-data.ts
(champ « notes_i18n », lu par l'appli pour afficher les nouveautés dans la langue choisie).
Usage : python scripts/latest_json.py <installateur.exe> <dossier de sortie>
"""
import datetime, io, json, os, re, sys

root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
exe, out = sys.argv[1], sys.argv[2]
ver = json.load(io.open(os.path.join(root, "package.json"), encoding="utf-8"))["version"]
entry = next(e for e in json.load(io.open(os.path.join(root, "src", "changelog.json"), encoding="utf-8")) if e["version"] == ver)
data = io.open(os.path.join(root, "src", "i18n-data.ts"), encoding="utf-8").read()
cols = json.loads(re.search(r"export const COLS = (\[.*?\]);", data).group(1))
dic = {}
for line in data.splitlines():
    m = re.match(r'\s*("(?:[^"\\]|\\.)*"): (\[.*\]),\s*$', line)
    if m:
        dic[json.loads(m.group(1))] = json.loads(m.group(2))
missing = [i for i in entry["items"] if i not in dic]
if missing:
    sys.exit("traductions manquantes dans i18n-data.ts :\n" + "\n".join(missing))
i18n = {c: [dic[i][k] for i in entry["items"]] for k, c in enumerate(cols)}
notes = "\n".join(f"- {i}" for i in entry["items"])
name = os.path.basename(exe)
latest = {
    "version": ver,
    "notes": notes,
    "notes_i18n": i18n,
    "pub_date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "platforms": {"windows-x86_64": {
        "signature": open(exe + ".sig").read().strip(),
        "url": f"https://github.com/virtualsadness/FlashRec-releases/releases/download/v{ver}/{name}",
    }},
}
os.makedirs(out, exist_ok=True)
json.dump(latest, io.open(os.path.join(out, "latest.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=2)
io.open(os.path.join(out, "notes.md"), "w", encoding="utf-8").write(
    f"## FlashRec {ver} : {entry['title']}\n\n{notes}\n\nLa mise à jour se fait depuis l'appli : bouton « Nouvelle version » en haut à droite.\n")
print(f"latest.json {ver} : {len(entry['items'])} nouveautés, {len(cols)} langues")
