#!/usr/bin/env python3
"""Cut a release in the working copy: every file that names the version.

    python3 .github/scripts/cut-release.py 1.2.5          write the changes
    python3 .github/scripts/cut-release.py 1.2.5 --check  say what would change

It changes app/Cargo.toml, app/Cargo.lock, CHANGELOG.md, the version sentence of the
API reference, the readmes, their version badge and the guide's exports, and prints what is left to
do by hand. It commits nothing, tags nothing and publishes nothing. All changes
are worked out before the first file is written, so an error leaves the working
copy as it was.
"""
import argparse
import datetime
import difflib
import importlib.util
from pathlib import Path
import re
import shutil
import sys
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[2]
VERSION = r'\d+\.\d+\.\d+'
IMAGE = 'ghcr.io/silenthooligan/localsky:'
# What the exports are made from, beside docs/src.
EXPORT_SOURCES = ['app/Cargo.toml', 'app/src/api/info.rs', 'app/crates/localsky-model/src/gates_catalog.rs']
EXPORTS = ['docs/src/openapi.json', 'docs/src/llms.txt', 'docs/src/llms-full.txt']
# The three readmes show this file: ours, so no outside service has to answer for it.
BADGE = 'docs/assets/badges/release.svg'


def read(path):
    return path.read_text(encoding='utf-8')


def write(path, text):
    # Keep the line ends the file has: a Windows checkout has its own.
    crlf = path.exists() and b'\r\n' in path.read_bytes()
    path.write_text(text, encoding='utf-8', newline='\r\n' if crlf else '\n')


def replace_once(text, pattern, new, where):
    text, count = re.subn(pattern, lambda _: new, text, flags=re.M)
    if count != 1:
        raise ValueError(f'{where}: expected one place to change, found {count}')
    return text


def current_version(manifest):
    # One version for every crate of the program. It stands before the first dependency.
    found = re.search(rf'^\[workspace\.package\]\n(?:(?!\[).*\n)*?version = "({VERSION})"$', manifest, re.M)
    if not found:
        raise ValueError('app/Cargo.toml: no version in [workspace.package]')
    return found.group(1)


def cut_manifest(text, old, new):
    current_version(text)
    return text.replace(f'\nversion = "{old}"\n', f'\nversion = "{new}"\n', 1)


def crates(manifest):
    """The program and the crates beside it, which are named after their folders."""
    return ['localsky'] + [Path(member).name for member in tomllib.loads(manifest)['workspace']['members']]


def cut_lock(text, names, old, new):
    for name in names:
        text = replace_once(text, rf'^name = "{re.escape(name)}"\nversion = "{re.escape(old)}"$',
                            f'name = "{name}"\nversion = "{new}"', 'app/Cargo.lock')
    return text


# The section becomes the text of the GitHub release. It names what is new, security and
# fixes in a few short lines; 1.2.5 went out with 3,500 words.
RELEASE_WORDS = 130


def cut_changelog(text, new, today):
    if re.search(rf'^## \[{re.escape(new)}\]', text, re.M):
        raise ValueError(f'CHANGELOG.md already has a section for {new}')
    section = re.search(r'^## \[Unreleased\]\n(.*?)(?=^## \[|\Z)', text, re.M | re.S)
    if not section or not section.group(1).strip():
        raise ValueError('CHANGELOG.md: nothing stands under [Unreleased]')
    words = len(section.group(1).split())
    if words > RELEASE_WORDS:
        raise ValueError(f'CHANGELOG.md: [Unreleased] has {words} words, at most {RELEASE_WORDS}. '
                         'Name what is new, security and fixes in short lines, without the details.')
    return replace_once(text, r'^## \[Unreleased\]$', f'## [Unreleased]\n\n## [{new}] - {today}', 'CHANGELOG.md')


def cut_api_reference(text, new, api):
    return replace_once(text, rf'LocalSky \*\*{VERSION}\*\* uses response contract \*\*{VERSION}\*\*',
                        f'LocalSky **{new}** uses response contract **{api}**', 'docs/src/api.md')


def cut_readme(text, old, new):
    """The image tag of the version before, and the heading over what is new."""
    text = re.sub(re.escape(IMAGE + old) + r'(?![\w.-])', IMAGE + new, text)
    return re.sub(r'^\*\*New in \d+\.\d+\*\*$', f'**New in {new.rpartition(".")[0]}**', text, flags=re.M)


def badge(label, value, color):
    """A readme badge in the size of GitHub's own. A picture cannot bring its font
    along, so each text is held to a width that is worked out here."""
    def width(text):
        return sum(4 if sign in ' .ijl' else 7 for sign in text)

    left, right = width(label) + 12, width(value) + 12
    texts = ''.join(
        f'<text x="{x}" y="14" textLength="{width(text)}" lengthAdjust="spacingAndGlyphs">{text}</text>'
        for x, text in ((6, label), (left + 6, value)))
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{left + right}" height="20" role="img" '
            f'aria-label="{label}: {value}"><title>{label}: {value}</title>'
            f'<clipPath id="a"><rect width="{left + right}" height="20" rx="3"/></clipPath>'
            f'<g clip-path="url(#a)"><path fill="#24292e" d="M0 0h{left}v20H0z"/>'
            f'<path fill="{color}" d="M{left} 0h{right}v20H{left}z"/></g>'
            f'<g fill="#fff" font-family="DejaVu Sans,Verdana,sans-serif" font-size="11">{texts}</g></svg>\n')


def release_badge(version):
    return badge('release', f'v{version}', '#126089')


def exports(root, changed):
    """The guide's exports as they will be once the changed files are written."""
    path = root / '.github/scripts/build-doc-assets.py'
    spec = importlib.util.spec_from_file_location('build_doc_assets', path)
    builder = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(builder)
    with tempfile.TemporaryDirectory() as temp:
        copy = Path(temp)
        shutil.copytree(root / 'docs/src', copy / 'docs/src')
        shutil.copytree(root / 'app/src/persistence/migrations', copy / 'app/src/persistence/migrations')
        for name in EXPORT_SOURCES:
            (copy / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(root / name, copy / name)
        for name, text in changed.items():
            if (copy / name).exists():
                (copy / name).write_text(text, encoding='utf-8', newline='\n')
        builder.ROOT, builder.DOCS = copy, copy / 'docs/src'
        return {'docs/src/' + name: text for name, text in builder.outputs().items()}


def plan(root, new, today):
    """The version before, and the new text of every file that changes."""
    if not re.fullmatch(VERSION, new):
        raise ValueError(f'{new} is not a version like 1.2.5')
    manifest = read(root / 'app/Cargo.toml')
    old = current_version(manifest)
    if tuple(map(int, new.split('.'))) <= tuple(map(int, old.split('.'))):
        raise ValueError(f'{new} does not come after {old}, the version in app/Cargo.toml')
    api = re.search(r'pub const API_VERSION: &str = "([^"]+)"', read(root / 'app/src/api/info.rs')).group(1)
    files = {
        'app/Cargo.toml': cut_manifest(manifest, old, new),
        'app/Cargo.lock': cut_lock(read(root / 'app/Cargo.lock'), crates(manifest), old, new),
        'CHANGELOG.md': cut_changelog(read(root / 'CHANGELOG.md'), new, today),
        'docs/src/api.md': cut_api_reference(read(root / 'docs/src/api.md'), new, api),
        BADGE: release_badge(new),
    }
    # The public tree has one readme, the source tree two.
    for name in ('README.md', 'README.public.md'):
        if (root / name).exists():
            files[name] = cut_readme(read(root / name), old, new)
    files.update(exports(root, files))
    return old, {name: text for name, text in files.items()
                 if not (root / name).exists() or read(root / name) != text}


def left_by_hand(root, old, new):
    steps = []
    if old.rpartition('.')[0] != new.rpartition('.')[0]:
        steps.append(f'README.public.md: the heading says {new.rpartition(".")[0]} now; '
                     'write the lines below it for this release.')
    for name in ('README.md', 'README.public.md'):
        if (root / name).exists():
            for number, line in enumerate(read(root / name).splitlines(), 1):
                if re.search(rf'(?<![\w.]){re.escape(old)}(?![\w.])', line.replace(IMAGE + old, '')):
                    steps.append(f'{name}:{number} still names {old}. Read whether it should.')
    return steps + [
        f'README.public.md: what is new in {new}, and new pictures in docs/assets/screenshots/ '
        'when the interface changed.',
        f'CHANGELOG.md: read the section {new} once as a user.',
        f'localsky-ha: the version in manifest.json ({new}), its readme, its release.',
        f'localsky-apps: its readme and its release {new}, after the image is published.',
        f'The tag v{new}, after the public checks passed on exactly this commit.',
        'After publication: the digest of the new image, and with it the two pins '
        '(localsky and localsky-demo) in deploy/prod/docker-compose.yml.',
    ]


def main(argv=None, root=ROOT):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('version', help='the version to cut, such as 1.2.5')
    parser.add_argument('--check', action='store_true', help='change nothing; say what would change')
    args = parser.parse_args(argv)
    try:
        old, files = plan(root, args.version, datetime.date.today().isoformat())
    except ValueError as error:
        print(f'Nothing was changed. {error}', file=sys.stderr)
        return 1
    print(f'{old} to {args.version}: ' + ('would change' if args.check else 'changed'))
    for name, text in files.items():
        before = read(root / name).splitlines() if (root / name).exists() else []
        added = [line[1:].strip() for line in difflib.unified_diff(before, text.splitlines(), n=0, lineterm='')
                 if line.startswith('+') and not line.startswith('+++ ') and line[1:].strip()]
        print(f'  {name}')
        for line in added[:8]:
            print(f'      {line[:110]}')
        if len(added) > 8:
            print(f'      and {len(added) - 8} more lines')
        if not args.check:
            write(root / name, text)
    print('Left to do by hand:')
    for step in left_by_hand(root, old, args.version):
        print(f'  - {step}')
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
