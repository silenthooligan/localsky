"""The reference pages of the guide's API part, from docs/src/openapi-full.json.

build-doc-assets.py calls this. The file comes from the program itself
(app/src/api/describe), so nothing on these pages is written by hand; what a
generator cannot say is on the other API pages.
"""
import base64
import gzip
import json
import re

SCHEMAS = '#/components/schemas/'
# The page of each group. A group without one stops the build.
PAGES = {
    'Server and health': ('api-routes-server.md', 'Server routes'),
    'Weather and forecasts': ('api-routes-weather.md', 'Weather routes'),
    'Watering and history': ('api-routes-watering.md', 'Watering routes'),
    'Zones': ('api-routes-zones.md', 'Zone routes'),
    'Sources and devices': ('api-routes-devices.md', 'Device routes'),
    'Settings and notifications': ('api-routes-settings.md', 'Settings routes'),
    'Setup, accounts and backup': ('api-routes-setup.md', 'Setup and backup routes'),
}
INDEX = ('api-routes.md', 'All routes')
ACCESS = {
    'open': 'Everybody',
    'sign-in': 'Signed in',
    'trusted': 'Signed in or at home',
    'account': 'Always signed in',
}
METHODS = ['get', 'post', 'put', 'patch', 'delete']


def anchor(heading):
    """The id mdBook gives a heading."""
    kept = (c for c in heading.replace('`', '') if c.isalnum() or c in '_- ')
    return ''.join(kept).lower().replace(' ', '-')


def capital(text):
    return text[:1].upper() + text[1:]


def cell(text):
    return ' '.join(str(text).split()).replace('|', '\\|')


def table(head, rows):
    lines = ['| ' + ' | '.join(row) + ' |' for row in [head, ['---'] * len(head), *rows]]
    return '\n'.join(lines)


def refs(value):
    """Every type a part of the file points to, in reading order."""
    if isinstance(value, dict):
        target = value.get('$ref', '')
        if target.startswith(SCHEMAS):
            yield target[len(SCHEMAS):]
        for key in value:
            yield from refs(value[key])
    elif isinstance(value, list):
        for item in value:
            yield from refs(item)


def reachable(value, schemas):
    """The types a part of the file needs, each once."""
    found = []
    waiting = list(refs(value))
    while waiting:
        name = waiting.pop(0)
        if name not in found:
            found.append(name)
            waiting = list(refs(schemas[name])) + waiting
    return found


class Pages:
    def __init__(self, document):
        self.document = document
        self.schemas = document['components']['schemas']
        self.groups = [(tag['name'], tag['description']) for tag in document['tags']]
        self.routes = {name: [] for name, _ in self.groups}
        for path, methods in document['paths'].items():
            for method in sorted(methods, key=METHODS.index):
                operation = methods[method]
                self.routes[operation['tags'][0]].append((method.upper(), path, operation))
        for name in self.routes:
            if name not in PAGES:
                raise SystemExit(f'doc_api_pages.py has no page for the group {name!r}')
        # A type stands on the page of the group with the most routes that need
        # it for more than a refusal.
        self.needed, uses = {}, {}
        for name, _ in self.groups:
            operations = [self.whole(operation) for _, _, operation in self.routes[name]]
            self.needed[name] = reachable(operations, self.schemas)
            for operation in operations:
                good = [answer for status, answer in operation['responses'].items() if status[0] in '23']
                for schema in reachable([operation.get('requestBody'), good], self.schemas):
                    counts = uses.setdefault(schema, dict.fromkeys(self.routes, 0))
                    counts[name] += 1
        self.home = {}
        for name in self.routes:
            for schema in self.needed[name]:
                counts = uses.get(schema)
                self.home.setdefault(schema, max(counts, key=counts.get) if counts else name)

    def whole(self, operation):
        """An operation with what it shares with others in its place."""
        shared = self.document['components'].get('responses', {})
        responses = {
            status: shared[answer['$ref'].rsplit('/', 1)[1]] if '$ref' in answer else answer
            for status, answer in operation['responses'].items()
        }
        return {**operation, 'responses': responses}

    def outputs(self):
        pages = {INDEX[0]: self.index()}
        for name, words in self.groups:
            pages[PAGES[name][0]] = self.page(name, words)
        return pages

    # Pages

    def index(self):
        parts = [
            f'# {INDEX[1]}',
            'These pages list every route of the server and every field of its answers. They are '
            'built from the description the server gives of itself at `/api/v1/openapi.json`, '
            'which you can also [download](openapi-full.json) for a client generator. How to '
            'make a token and what a value means is in the [API reference](api.md).',
            'Every address starts with `/api/v1`. "Who may ask" is one of these:',
            table(['Who may ask', 'What that means'], [
                [ACCESS['open'], 'Answers without a token.'],
                [ACCESS['sign-in'], 'Needs a token or a session when sign-in is on.'],
                [ACCESS['trusted'], 'The same, and with sign-in off only this machine, the home '
                                    'network and trusted networks get an answer without a token.'],
                [ACCESS['account'], 'Needs a token or a session, also at home and with sign-in off.'],
            ]),
            'A refusal is an [`Error`](%s) with the status of the route.' % self.address('Error'),
        ]
        for name, words in self.groups:
            page, title = PAGES[name]
            parts += [f'## {title}', f'{words} [Details]({page})', self.listing(name, page)]
        return '\n\n'.join(parts) + '\n'

    def listing(self, name, page=''):
        rows = []
        for method, path, operation in self.routes[name]:
            heading = f'{method} {path}'
            what = operation['summary'] + (' (old)' if operation.get('deprecated') else '')
            who = ACCESS[operation['x-localsky-access']]
            rows.append([f'[`{heading}`]({page}#{anchor(heading)})', cell(what), who])
        return table(['Route', 'What it is for', 'Who may ask'], rows)

    def page(self, name, words):
        parts = [f'# {PAGES[name][1]}', words]
        parts.append(f'Every address starts with `/api/v1`. [All routes]({INDEX[0]})')
        parts.append(self.listing(name))
        for method, path, operation in self.routes[name]:
            parts += self.route(f'{method} {path}', self.whole(operation), PAGES[name][0])
        types = [schema for schema in self.needed[name] if self.home[schema] == name]
        if types:
            parts += ['## Fields', 'The types the routes above take and answer with.']
        for schema in types:
            parts += self.type(schema, PAGES[name][0])
        headings = [part for part in parts if part.startswith('#')]
        ids = [anchor(heading.lstrip('# ')) for heading in headings]
        twice = sorted({i for i in ids if ids.count(i) > 1})
        if twice:
            raise SystemExit(f'{PAGES[name][0]} has two headings with the id {twice}')
        return '\n\n'.join(parts) + '\n'

    def route(self, heading, operation, page):
        yield f'## `{heading}`'
        words = operation['summary'] + '.'
        if operation.get('deprecated'):
            words += ' Kept for old clients.'
        if operation.get('description'):
            words += ' ' + operation['description'].replace('\n\n', ' ')
        yield words
        parameters = operation.get('parameters', [])
        if parameters:
            rows = []
            for parameter in parameters:
                schema = parameter['schema']
                needed = 'yes' if parameter.get('required') else 'no'
                rows.append([
                    f"`{parameter['name']}`", self.kind(schema, page), needed,
                    self.words(schema, parameter.get('description', ''), True),
                ])
            yield table(['Parameter', 'Type', 'Needed', 'What it is'], rows)
        body = operation.get('requestBody')
        if body:
            words = f"**Send** {self.content(body['content'], page)}. {body['description']}"
            yield words if body.get('required') else words + ' You can leave it out.'
        rows = []
        for status, answer in operation['responses'].items():
            if status == 'default':
                continue
            what = answer['description']
            if status[0] in '23' or not self.is_error(answer):
                content = self.content(answer.get('content', {}), page)
                what += f' {capital(content)}.' if content else ' No content.'
            for name, header in answer.get('headers', {}).items():
                words = header['description']
                what += f' The header `{name}` is {words[0].lower()}{words[1:]}'
            rows.append([f'`{status}`', cell(what)])
        yield table(['Status', 'What it says'], rows)
        for answer in operation['responses'].values():
            events = answer.get('x-localsky-events')
            if events:
                rows = [[f'`{name}`', self.kind(schema, page)] for name, schema in events.items()]
                yield table(['Event', 'Its data'], rows)

    def is_error(self, answer):
        schema = answer.get('content', {}).get('application/json', {}).get('schema', {})
        return schema.get('$ref') == SCHEMAS + 'Error'

    def content(self, content, page):
        """What a body holds, as words."""
        kinds = []
        for kind, form in content.items():
            schema = form.get('schema')
            if kind == 'application/json' and schema:
                kinds.append(self.kind(schema, page))
            elif kind == 'text/event-stream':
                kinds.append('a stream of events')
            else:
                kinds.append(f'`{kind}`')
        return ' or '.join(kinds)

    # Types

    def address(self, name, page=''):
        home = PAGES[self.home[name]][0]
        return ('' if home == page else home) + '#' + anchor(name)

    def kind(self, schema, page):
        """The type of one value."""
        if schema is True or not schema:
            return 'any value'
        if '$ref' in schema:
            name = schema['$ref'][len(SCHEMAS):]
            return f'[`{name}`]({self.address(name, page)})'
        for forms in ('anyOf', 'oneOf'):
            if forms in schema:
                found = []
                for form in schema[forms]:
                    kind = self.kind(form, page)
                    if kind not in found:
                        found.append(kind)
                return ' or '.join(sorted(found, key=lambda kind: kind == 'null'))
        kinds = schema.get('type')
        if kinds is None:
            values = schema.get('enum', [schema.get('const')])
            return 'string' if all(isinstance(value, str) for value in values) else 'any value'
        kinds = kinds if isinstance(kinds, list) else [kinds]
        return ' or '.join(self.one(kind, schema, page) for kind in kinds)

    def one(self, kind, schema, page):
        if kind == 'array':
            if 'prefixItems' in schema:
                inner = ', '.join(self.kind(item, page) for item in schema['prefixItems'])
                return f'({inner})'
            return 'list of ' + self.kind(schema.get('items'), page)
        if kind == 'object':
            others = schema.get('additionalProperties')
            if isinstance(others, dict) and others and not schema.get('properties'):
                return 'object from name to ' + self.kind(others, page)
        return kind

    def words(self, schema, description=None, request=False):
        """What a value means and which it can be."""
        # Any value at all is written as true.
        schema = {} if schema is True else schema
        said = [schema.get('description', '') if description is None else description]
        if schema.get('deprecated'):
            said.append('Kept for old clients.')
        values = [value for value in schema.get('enum', []) if value is not None]
        if 'const' in schema:
            values = [schema['const']]
        if values:
            shown = ', '.join(f'`{value}`' for value in values)
            said.append(f'Always {shown}.' if len(values) == 1 else f'One of {shown}.')
        least, most = schema.get('minimum'), schema.get('maximum')
        if most is not None:
            said.append(f'From {least} to {most}.' if least is not None else f'At most {most}.')
        elif least:
            said.append(f'At least {least}.')
        if request and self.usual(schema):
            said.append(self.usual(schema))
        return cell(' '.join(part for part in said if part))

    def usual(self, schema):
        """What a field is when a request leaves it out, where that says something."""
        default = {} if schema is True else schema.get('default')
        if default in (None, '', [], {}) or isinstance(default, dict):
            return ''
        shown = default if isinstance(default, str) else json.dumps(default)
        return f'`{shown}` when left out.'

    def type(self, name, page):
        schema = self.schemas[name]
        request = self.sent_only(name)
        yield f'### `{name}`'
        if schema.get('description'):
            yield schema['description']
        fields = self.fields(schema, page, request)
        if fields:
            yield fields
        forms = schema.get('oneOf') or schema.get('anyOf') or []
        plain = [form for form in forms if not self.is_object(form)]
        if plain:
            rows = []
            for form in plain:
                if '$ref' in form:
                    rows.append([self.kind(form, page), ''])
                    continue
                values = form.get('enum', [form['const']] if 'const' in form else [])
                shown = ', '.join(f'`{value}`' for value in values)
                rows.append([shown or self.kind(form, page), cell(form.get('description', ''))])
            yield table(['Value', 'What it means'], rows)
        for form in forms:
            if self.is_object(form):
                yield from self.case(form, page, request)
        if not fields and not forms:
            words = self.words({**schema, 'description': ''})
            yield f'{capital(self.kind(schema, page))}. {words}'.strip()

    def is_object(self, schema):
        return schema.get('type') == 'object' or 'properties' in schema

    def case(self, form, page, request):
        """One form of a type that has several, told by the field with one value."""
        fields = form.get('properties', {})
        tags = [name for name, field in fields.items() if 'const' in field]
        said = ' and '.join(f"`{tag}` is `{fields[tag]['const']}`" for tag in tags)
        words = [f'When {said}:' if said else 'Or:', form.get('description', '')]
        others = {name: field for name, field in fields.items() if name not in tags}
        rest = self.fields({**form, 'properties': others}, page, request)
        if not rest:
            words = [words[0], form.get('description') or 'nothing else.']
        yield ' '.join(word for word in words if word)
        if rest:
            yield rest

    def fields(self, schema, page, request):
        fields = schema.get('properties', {})
        if not fields:
            return ''
        # The order of the program, as far as the file has it, then by name.
        required = [name for name in schema.get('required', []) if name in fields]
        rows = []
        for name in required + [name for name in fields if name not in required]:
            field = fields[name]
            words = self.words(field, None, request)
            if name not in required:
                note = 'Not always there.'
                if request:
                    note = '' if self.usual(field) else 'Can be left out.'
                words = f'{words} {note}'.strip()
            rows.append([f'`{name}`', self.kind(field, page), words])
        return table(['Field', 'Type', 'What it is'], rows)

    def sent_only(self, name):
        """Whether the type is only in requests."""
        if not hasattr(self, 'answered'):
            answers = [
                self.whole(operation)['responses']
                for routes in self.routes.values() for _, _, operation in routes
            ]
            self.answered = set(reachable(answers, self.schemas))
        return name not in self.answered


def outputs(document):
    return Pages(document).outputs()


# The file for clients that only read

READ = [
    '/info', '/snapshot', '/forecast/snapshot', '/forecast/window', '/forecast/tracks',
    '/forecast/archive', '/irrigation/snapshot', '/irrigation/history', '/health',
]


def read_profile(document):
    """The part of the description a dashboard or an AI tool needs."""
    paths = {path: {'get': document['paths'][path]['get']} for path in READ}
    responses = document['components']['responses']
    needed = set(reachable([paths, responses], document['components']['schemas']))
    schemas = document['components']['schemas']
    return {
        'openapi': document['openapi'],
        'info': {
            **document['info'],
            'title': 'LocalSky API read profile',
            'description': 'Some of the read routes, for dashboards, automations and AI tools. '
                           + document['info']['description']
                           + ' A LocalSky token is not limited to reading: it can also use the '
                           'routes that are not in this file.',
        },
        'servers': [{
            'url': 'http://localhost:8090/api/v1',
            'description': 'Put the address of your LocalSky here, with /api/v1.',
        }],
        'security': document['security'],
        'paths': paths,
        'components': {
            'securitySchemes': document['components']['securitySchemes'],
            'responses': responses,
            'schemas': {name: schema for name, schema in schemas.items() if name in needed},
        },
    }


def from_log(log):
    """The file out of the log of the test that found it out of date."""
    parts = {int(n): part for n, part in re.findall(r'API-DESCRIPTION (\d+) (\S+)', log)}
    try:
        packed = ''.join(parts[n] for n in range(len(parts)))
        return gzip.decompress(base64.b64decode(packed, validate=True)).decode('utf-8')
    except (KeyError, ValueError, EOFError, gzip.BadGzipFile) as error:
        raise SystemExit(f'the log has {len(parts)} parts of the description, not all') from error
