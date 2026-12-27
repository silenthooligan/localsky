"""The reference pages of the API, from a small description and the real one."""
import base64
import gzip
import json
from pathlib import Path
import re
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import doc_api_pages  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]


def ref(name):
    return {'$ref': doc_api_pages.SCHEMAS + name}


def small():
    """Two groups that share a type, with one of everything the pages show."""
    fail = {'description': 'No.', 'content': {'application/json': {'schema': ref('Error')}}}
    old = {**fail, 'headers': {'X-Copy': {'description': 'The copy it has.', 'schema': {'type': 'string'}}}}

    def answer(schema, **more):
        content = {'application/json': {'schema': schema}}
        return {'200': {'description': 'Fine.', 'content': content}, 'default': {
            '$ref': '#/components/responses/Error'}, **more}

    return {
        'openapi': '3.1.0',
        'info': {'title': 'T', 'version': '1.0.0', 'description': 'D.'},
        'security': [{'token': []}],
        'tags': [{'name': 'Server and health', 'description': 'About the server.'},
                 {'name': 'Zones', 'description': 'About zones.'}],
        'paths': {
            '/info': {'get': {
                'operationId': 'a', 'tags': ['Server and health'], 'summary': 'Which server',
                'x-localsky-access': 'open', 'responses': answer(ref('Info'))}},
            '/zones/{id}': {
                'post': {
                    'operationId': 'b', 'tags': ['Zones'], 'summary': 'Change a zone',
                    'description': 'At once.\n\nNeeds more.', 'x-localsky-access': 'trusted',
                    'parameters': [
                        {'name': 'id', 'in': 'path', 'required': True, 'description': 'Which.',
                         'schema': {'type': 'string'}},
                        {'name': 'X-Copy', 'in': 'header', 'description': 'A header.',
                         'schema': {'type': 'string'}},
                        {'name': 'days', 'in': 'query', 'description': 'How many.', 'schema': {
                            'type': 'integer', 'default': 7, 'minimum': 1, 'maximum': 30}}],
                    'requestBody': {'description': 'The change.', 'required': False, 'content': {
                        'application/json': {'schema': ref('Change')}}},
                    'responses': answer({'type': 'array', 'items': ref('Info')}, **{'404': fail, '409': old})},
                'get': {
                    'operationId': 'c', 'tags': ['Zones'], 'summary': 'Watch a zone',
                    'x-localsky-access': 'sign-in', 'deprecated': True, 'responses': {'200': {
                        'description': 'Events.', 'x-localsky-events': {'zone': ref('Info')},
                        'content': {'text/event-stream': {'schema': {'type': 'string'}}}}}}},
        },
        'components': {
            'responses': {'Error': fail},
            'securitySchemes': {'token': {'type': 'http', 'scheme': 'bearer'}},
            'schemas': {
                'Error': {'type': 'object', 'properties': {'error': {'type': 'string'}}},
                'Info': {'type': 'object', 'required': ['name', 'kind'], 'properties': {
                    'extra': {'type': 'boolean', 'description': 'More.'},
                    'pair': {'type': 'array', 'prefixItems': [{'type': 'string'}, True]},
                    'kind': ref('Kind'),
                    'name': {'type': ['string', 'null'], 'description': 'Its name | alias.'}}},
                'Kind': {'description': 'What it is.', 'oneOf': [
                    {'const': 'big', 'description': 'A big one.'},
                    {'type': 'string', 'enum': ['small', 'flat']}]},
                'Change': {'description': 'What to do.', 'oneOf': [
                    {'type': 'object', 'required': ['kind', 'seconds'], 'description': 'Water.',
                     'properties': {'kind': {'type': 'string', 'const': 'run'},
                                    'seconds': {'type': 'integer', 'minimum': 0}}},
                    {'type': 'object', 'required': ['kind'], 'description': 'Stop it.',
                     'properties': {'kind': {'type': 'string', 'const': 'stop'}}}]},
            },
        },
    }


class ReferencePageTests(unittest.TestCase):
    def test_a_route_shows_who_may_ask_what_to_send_and_what_comes_back(self):
        page = doc_api_pages.outputs(small())['api-routes-zones.md']
        for line in [
            '| [`POST /zones/{id}`](#post-zonesid) | Change a zone | Signed in or at home |',
            '| [`GET /zones/{id}`](#get-zonesid) | Watch a zone (old) | Signed in |',
            '## `POST /zones/{id}`',
            'Change a zone. At once. Needs more.',
            '| `id` | string | yes | Which. |',
            '| `X-Copy` | string | no | A header. |',
            '| `days` | integer | no | How many. From 1 to 30. `7` when left out. |',
            '**Send** [`Change`](#change). The change. You can leave it out.',
            '| `200` | Fine. List of [`Info`](#info). |',
            '| `404` | No. |',
            '| `409` | No. The header `X-Copy` is the copy it has. |',
            '| `200` | Events. A stream of events. |',
            '| `zone` | [`Info`](#info) |',
            'When `kind` is `run`: Water.',
            '| `seconds` | integer |  |',
            'When `kind` is `stop`: Stop it.',
        ]:
            self.assertIn(line, page.split('\n'))

    def test_a_type_stands_where_most_routes_need_it_with_its_fields_in_order(self):
        pages = doc_api_pages.outputs(small())
        self.assertIn('| `200` | Fine. [`Info`](api-routes-zones.md#info). |', pages['api-routes-server.md'])
        self.assertIn('### `Error`', pages['api-routes-server.md'])
        self.assertNotIn('### `Info`', pages['api-routes-server.md'])
        page = pages['api-routes-zones.md']
        self.assertIn('''### `Info`

| Field | Type | What it is |
| --- | --- | --- |
| `name` | string or null | Its name \\| alias. |
| `kind` | [`Kind`](#kind) |  |
| `extra` | boolean | More. Not always there. |
| `pair` | (string, any value) | Not always there. |
''', page)
        self.assertIn('| `big` | A big one. |\n| `small`, `flat` |  |', page)

    def test_a_field_renamed_in_the_description_is_renamed_on_the_page(self):
        document = small()
        fields = document['components']['schemas']['Info']
        fields['properties']['title'] = fields['properties'].pop('name')
        fields['required'][0] = 'title'
        page = doc_api_pages.outputs(document)['api-routes-zones.md']
        self.assertIn('| `title` | string or null |', page)
        self.assertNotIn('| `name` |', page)

    def test_a_group_without_a_page_stops_the_build(self):
        document = small()
        document['tags'][0]['name'] = 'New'
        document['paths']['/info']['get']['tags'] = ['New']
        with self.assertRaisesRegex(SystemExit, 'no page for the group'):
            doc_api_pages.outputs(document)

    def test_the_file_comes_out_of_a_log_that_puts_its_own_words_before_each_line(self):
        text = json.dumps(small())
        packed = base64.b64encode(gzip.compress(text.encode())).decode()
        parts = [packed[at:at + 160] for at in range(0, len(packed), 160)]
        lines = [f'2026-01-01T00:00:00Z #21 9.1 API-DESCRIPTION {n} {part}'
                 for n, part in enumerate(parts)]
        log = 'first\n' + '\n'.join(reversed(lines)) + '\nlast\n'
        self.assertEqual(doc_api_pages.from_log(log), text)
        with self.assertRaises(SystemExit):
            doc_api_pages.from_log('\n'.join(lines[:-1]))


class CheckedInFileTests(unittest.TestCase):
    """The real file: every route and every field is on a page."""

    def setUp(self):
        file = ROOT/'docs/src/openapi-full.json'
        self.document = json.loads(file.read_text(encoding='utf-8'))
        self.pages = doc_api_pages.outputs(self.document)

    def test_every_route_and_field_is_on_a_page(self):
        text = '\n'.join(self.pages.values())
        for path, methods in self.document['paths'].items():
            for method in methods:
                self.assertIn(f'## `{method.upper()} {path}`', text)
        for name, schema in self.document['components']['schemas'].items():
            _, found, after = text.partition(f'### `{name}`\n')
            self.assertTrue(found, name)
            section = re.split(r'^#', after, maxsplit=1, flags=re.M)[0]
            for form in [schema, *schema.get('oneOf', []), *schema.get('anyOf', [])]:
                for field in form.get('properties', {}):
                    self.assertIn(f'`{field}`', section, name)

    def test_every_page_is_in_the_summary(self):
        summary = (ROOT/'docs/src/SUMMARY.md').read_text(encoding='utf-8')
        for name in self.pages:
            self.assertIn(f'({name})', summary)

    def test_every_reference_of_the_read_profile_is_in_it(self):
        profile = doc_api_pages.read_profile(self.document)
        schemas = profile['components']['schemas']
        self.assertEqual(set(doc_api_pages.refs(profile)) - set(schemas), set())
        self.assertLess(len(schemas), len(self.document['components']['schemas']))


if __name__ == '__main__':
    unittest.main()
