#!/usr/bin/env python3
"""Build the API reference pages, the read profile and the AI exports of the guide."""
import argparse
import json
from pathlib import Path
import re
import sys
import tomllib

sys.path.insert(0, str(Path(__file__).resolve().parent))
import doc_api_pages  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
DOCS = ROOT / 'docs/src'
# What the server sends at /api/v1/openapi.json; app/src/api/describe builds it.
API = 'openapi-full.json'


def outputs():
    version = re.search(r'pub const API_VERSION: &str = "([^"]+)"', (ROOT/'app/src/api/info.rs').read_text()).group(1)
    package = tomllib.loads((ROOT/'app/Cargo.toml').read_text())['workspace']['package']['version']
    document = json.loads((DOCS/API).read_text(encoding='utf-8'))
    pages = doc_api_pages.outputs(document)
    summary = (DOCS/'SUMMARY.md').read_text(encoding='utf-8')
    chapters = re.findall(r'\[([^\]]+)\]\(([^)]+\.md)\)', summary)
    index = ['# LocalSky', '', f'> Self-hosted weather and irrigation. Guide for service {package}, API {version}.', '', 'Use recorded history for past outcomes and water_plan for projections. Preserve nulls, units, source identity, observation age, and forecast coverage. LocalSky API tokens are not read-scoped.', '', '## Guides']
    full = [f'# LocalSky guide\n\nService {package}; API {version}.\n']
    for title, filename in chapters:
        index.append(f'- [{title}](https://localsky.io/docs/{filename[:-3]}.html): {title}.')
        page = pages.get(filename) or (DOCS/filename).read_text(encoding='utf-8')
        page = page.replace('{{LOCALSKY_VERSION}}', package).replace('{{LOCALSKY_API_VERSION}}', version)
        page = re.sub(r'\{\{LOCALSKY_DB_MIGRATIONS\}\}', str(len(list((ROOT/'app/src/persistence/migrations').glob('M*.sql')))), page)
        page = page.replace('{{LOCALSKY_SKIP_RULES}}', str(len(re.findall(r'^ {8}\($', (ROOT/'app/crates/localsky-model/src/gates_catalog.rs').read_text(), re.M))))
        full.append(f'\n---\n\nSource: https://localsky.io/docs/{filename[:-3]}.html\n\n{page}')
    index += ['', '## Connector files', '- [OpenAPI read profile](https://localsky.io/docs/openapi.json)', '- [OpenAPI description of every route](https://localsky.io/docs/openapi-full.json)', '- [Full guide text](https://localsky.io/docs/llms-full.txt)', '']
    profile = json.dumps(doc_api_pages.read_profile(document), indent=2, ensure_ascii=False)+'\n'
    return {**pages, 'openapi.json': profile, 'llms.txt': '\n'.join(index), 'llms-full.txt': '\n'.join(full)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--check', action='store_true', help='Fail if checked-in exports differ from sources.')
    parser.add_argument('--api-from', metavar='LOG', type=Path, help='First take the description of the API out of the log of the Rust test that found it out of date.')
    args = parser.parse_args()
    if args.api_from:
        text = doc_api_pages.from_log(args.api_from.read_text(encoding='utf-8', errors='replace'))
        (DOCS/API).write_text(text, encoding='utf-8', newline='\n')
    stale = []
    for name, content in outputs().items():
        path = DOCS/name
        if args.check:
            if not path.exists() or path.read_text(encoding='utf-8') != content:
                stale.append(name)
        else:
            path.write_text(content, encoding='utf-8', newline='\n')
    if stale:
        print('Regenerate documentation exports: '+', '.join(stale), file=sys.stderr)
        return 1
    print('Documentation exports '+('verified' if args.check else 'generated'))
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
