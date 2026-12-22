#!/usr/bin/env python3
"""The trial server end to end: a real process on a free port, spoken to over HTTP."""
import contextlib
import http.client
import io
import json
import os
import re
import secrets
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import trial as trial_module  # noqa: E402

CALLBACK = 'https://client.example/callback'
SURFACES = ('claude-control', 'duet-chat', 'duet-routine')


class Client:
    """What an MCP client does: discover, register, sign in, renew, call."""

    def __init__(self, base, trial_code):
        self.address, self.trial_code = urlsplit(base).netloc, trial_code
        self.base, self.resource = base, base + '/mcp'
        self.tokens = None

    def http(self, method, path, body=None, headers=None):
        connection = http.client.HTTPConnection(self.address, timeout=10)
        with contextlib.closing(connection):
            connection.request(method, path, body, headers or {})
            answer = connection.getresponse()
            return answer.status, answer.headers, answer.read().decode()

    def get_json(self, path):
        status, _, body = self.http('GET', path)
        assert status == 200, (status, body)
        return json.loads(body)

    def register(self, **fields):
        body = {'client_name': 'Test client', 'redirect_uris': [CALLBACK], **fields}
        status, _, answer = self.http('POST', '/register', json.dumps(body),
                                      {'Content-Type': 'application/json'})
        answer = json.loads(answer)
        self.client_id = answer.get('client_id', getattr(self, 'client_id', None))
        return status, answer

    def request(self, **changes):
        self.verifier = secrets.token_urlsafe(48)
        fields = {'response_type': 'code', 'client_id': self.client_id, 'redirect_uri': CALLBACK,
                  'code_challenge': trial_module.s256(self.verifier),
                  'code_challenge_method': 'S256', 'resource': self.resource,
                  'state': 'state & more', 'scope': 'sample_board offline_access', **changes}
        return {k: v for k, v in fields.items() if v is not None}

    def consent(self, trial_code=None, **changes):
        fields = {**self.request(**changes), 'trial_code': trial_code or self.trial_code()}
        return self.form('/authorize', fields)

    def form(self, path, fields):
        return self.http('POST', path, urlencode(fields),
                         {'Content-Type': 'application/x-www-form-urlencoded'})

    def code(self, **changes):
        status, headers, body = self.consent(**changes)
        assert status == 303, (status, body)
        return parse_qs(urlsplit(headers['Location']).query)['code'][0]

    def token(self, **fields):
        fields = {'client_id': self.client_id, 'resource': self.resource, **fields}
        status, _, body = self.form('/token', {k: v for k, v in fields.items() if v is not None})
        answer = json.loads(body)
        if status == 200:
            self.tokens = answer
        return status, answer

    def exchange(self, code, **changes):
        return self.token(**{'grant_type': 'authorization_code', 'code': code,
                             'redirect_uri': CALLBACK, 'code_verifier': self.verifier, **changes})

    def renew(self, refresh_token=None, **changes):
        return self.token(**{'grant_type': 'refresh_token',
                             'refresh_token': refresh_token or self.tokens['refresh_token'], **changes})

    def sign_in(self):
        self.register()
        status, answer = self.exchange(self.code())
        assert status == 200, answer
        return self

    def post(self, message, token=None, **headers):
        token = token or (self.tokens or {}).get('access_token')
        sent = {'Content-Type': 'application/json', 'Accept': 'application/json, text/event-stream',
                'User-Agent': 'test-agent/1', **headers}
        if token:
            sent['Authorization'] = 'Bearer ' + token
        body = message if isinstance(message, (str, bytes)) else json.dumps(message)
        status, answer_headers, answer = self.http('POST', '/mcp', body, sent)
        return status, answer_headers, json.loads(answer) if answer else None

    def rpc(self, method, params=None, **headers):
        message = {'jsonrpc': '2.0', 'id': 1, 'method': method, 'params': params or {}}
        return self.post(message, **{'MCP-Protocol-Version': '2025-11-25', **headers})

    def call(self, tool, **arguments):
        """(the tool's text, isError)"""
        status, _, answer = self.rpc('tools/call', {'name': tool, 'arguments': arguments})
        assert status == 200, (status, answer)
        return answer['result']['content'][0]['text'], answer['result']['isError']


class Process:
    """`trial.py` as the README runs it, with its terminal output kept."""

    def __init__(self, state_dir, *options, env=None):
        self.state_dir = state_dir
        self.lines, self.ready = [], threading.Event()
        self.process = subprocess.Popen(
            [sys.executable, '-B', str(HERE / 'trial.py'), '--port', '0', '--state-dir', state_dir, *options],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, env=env)
        self.reader = threading.Thread(target=self.read, daemon=True)
        self.reader.start()
        if not self.ready.wait(15):
            self.stop()
            raise AssertionError('no MCP URL:\n' + ''.join(self.lines))

    def read(self):
        for line in self.process.stdout:
            self.lines.append(line)
            if line.startswith('MCP URL:'):
                self.ready.set()

    def printed(self, prefix):
        return [line[len(prefix):].strip() for line in list(self.lines) if line.startswith(prefix)][-1]

    @property
    def base(self):
        return self.printed('MCP URL:')[:-len('/mcp')]

    def trial_code(self):
        return self.printed('Trial code:')

    def client(self):
        return Client(self.base, self.trial_code)

    def stop(self):
        self.process.terminate()
        self.process.wait(10)
        self.reader.join(10)
        self.process.stdout.close()


def command(state_dir, *options):
    return subprocess.run([sys.executable, '-B', str(HERE / 'trial.py'), '--state-dir', state_dir, *options],
                          capture_output=True, text=True, timeout=30)


class WithServer(unittest.TestCase):
    options = ()

    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix='mcp-trial-')
        self.addCleanup(folder.cleanup)
        self.state_dir = folder.name
        self.server = Process(self.state_dir, *self.options)
        self.addCleanup(self.server.stop)

    def events(self, name=None):
        return [e for e in trial_module.read_events(self.state_dir) if name in (None, e['event'])]


class Lifecycle(WithServer):
    options = ('--access-ttl', '4', '--refresh-grace', '0')

    def test_the_whole_gate(self):
        self.markers, self.never_logged = [], []
        client = self.server.client()

        # Discovery, from the 401 on.
        status, headers, _ = client.rpc('tools/list')
        self.assertEqual(status, 401)
        pointer = re.search(r'^Bearer resource_metadata="([^"]+)"', headers['WWW-Authenticate'])[1]
        self.assertNotIn('error=', headers['WWW-Authenticate'])
        resource = client.get_json(urlsplit(pointer).path)
        self.assertEqual(resource['resource'], client.resource)
        self.assertEqual(resource, client.get_json('/.well-known/oauth-protected-resource/mcp'))
        issuer = resource['authorization_servers'][0]
        metadata = client.get_json('/.well-known/oauth-authorization-server')
        self.assertEqual(metadata['issuer'], issuer)
        self.assertEqual(metadata['code_challenge_methods_supported'], ['S256'])
        self.assertIn('none', metadata['token_endpoint_auth_methods_supported'])
        self.assertIn('offline_access', metadata['scopes_supported'])
        self.assertEqual(metadata['registration_endpoint'], client.base + '/register')

        for surface in SURFACES:
            with self.subTest(surface):
                self.assertEqual(command(self.state_dir, '--phase', surface).returncode, 0)
                self.one_surface(self.server.client(), surface)

        result = command(self.state_dir, '--score')
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertEqual(result.stdout.count('  PASS  '), 12, result.stdout)
        self.assertNotIn('FAIL', result.stdout)
        self.assertIn('Gate: PASS', result.stdout)
        for marker in self.markers:
            self.assertIn(marker, result.stdout)

        # A second server on the same log starts from nothing.
        Process(self.state_dir).stop()
        result = command(self.state_dir, '--score')
        self.assertEqual((result.returncode, result.stdout.count('NOT RUN')), (1, 3), result.stdout)

        log = (Path(self.state_dir) / trial_module.LOG_NAME).read_text()
        for secret in self.never_logged:
            self.assertNotIn(secret, log)

    def one_surface(self, client, surface):
        used_code = self.server.trial_code()
        client.sign_in()
        first = client.tokens
        self.assertEqual(client.rpc('tools/list')[2]['result']['tools'], trial_module.TOOLS)
        self.assertEqual(client.rpc('initialize', {'protocolVersion': '2025-06-18'})[2]
                         ['result']['protocolVersion'], '2025-06-18')

        one, two = (json.loads(client.call('list_sample_board')[0]) for _ in range(2))
        self.assertRegex(one['marker'], r'^TRIAL-[0-9a-f]{12}$')
        self.assertNotEqual(one['marker'], two['marker'])
        self.assertEqual(one['tickets'][0]['key'], 'SAMPLE-1')
        self.assertEqual([e['marker'] for e in self.events('mcp.tool_call')[-2:]],
                         [one['marker'], two['marker']])

        time.sleep(4.1)
        status, headers, _ = client.rpc('tools/list')
        self.assertEqual(status, 401)
        self.assertIn('error="invalid_token"', headers['WWW-Authenticate'])
        self.assertIn('resource_metadata=', headers['WWW-Authenticate'])
        status, second = client.renew()
        self.assertEqual(status, 200)
        self.assertNotEqual(first['refresh_token'], second['refresh_token'])
        self.assertNotEqual(first['access_token'], second['access_token'])

        ticket = dict(title=f'Trial {surface}', description=f'Marker {one["marker"]}')
        written = client.call('create_sample_ticket', operation_id=surface, **ticket)
        self.assertFalse(written[1])
        self.assertEqual(client.call('create_sample_ticket', operation_id=surface, **ticket), written)
        text, failed = client.call('create_sample_ticket', operation_id=surface, title='Other', description='')
        self.assertTrue(failed)
        key = json.loads(written[0])['ticket']['key']
        self.assertIn(key, text)
        duplicate = json.loads(client.call('create_sample_ticket', **ticket)[0])
        self.assertEqual((duplicate['outcome'], duplicate['ticket']['key']), ('duplicate', key))
        board = json.loads(client.call('list_sample_board')[0])['tickets']
        self.assertEqual([t['title'] for t in board].count(ticket['title']), 1)
        self.assertEqual([e['outcome'] for e in self.events('mcp.tool_call')[-5:]],
                         ['created', 'replayed', 'refused', 'duplicate', 'listed'])
        self.assertEqual(self.events('mcp.tool_call')[-5]['markers_quoted'], [one['marker']])

        # The old refresh token is refused, and ends the line it came from.
        status, answer = client.renew(first['refresh_token'])
        self.assertEqual((status, answer['error']), (400, 'invalid_grant'))
        self.assertEqual(client.rpc('tools/list')[0], 401)
        self.assertEqual(client.renew(second['refresh_token'])[1]['error'], 'invalid_grant')
        self.markers += [one['marker'], two['marker']]
        self.never_logged += [used_code, first['access_token'], first['refresh_token'],
                              second['access_token'], second['refresh_token']]


class Refusals(WithServer):
    def test_authorization_requests(self):
        client = self.server.client()
        self.assertEqual(client.register(redirect_uris=['http://evil.example/cb'])[0], 400)
        self.assertEqual(client.register(redirect_uris=['javascript:alert(1)'])[0], 400)
        self.assertEqual(client.register(redirect_uris=[])[0], 400)
        status, answer = client.register(client_name='<b>bold</b>', token_endpoint_auth_method='client_secret_post')
        self.assertEqual((status, answer['token_endpoint_auth_method']), (201, 'none'))

        # The page names the client and the redirect address, as text.
        status, headers, page = client.http('GET', '/authorize?' + urlencode(client.request()))
        self.assertEqual(status, 200)
        self.assertIn('&lt;b&gt;bold&lt;/b&gt;', page)
        self.assertNotIn('<b>bold', page)
        self.assertIn(CALLBACK, page)
        self.assertIn("frame-ancestors 'none'", headers['Content-Security-Policy'])

        # An unknown client or address is never redirected to.
        for changes in ({'client_id': 'nobody'}, {'redirect_uri': CALLBACK + '/'},
                        {'redirect_uri': CALLBACK + '?a=1'}):
            status, headers, _ = client.consent(**changes)
            self.assertEqual((status, headers['Location']), (400, None), changes)
        for changes, error in (({'code_challenge_method': 'plain'}, 'invalid_request'),
                               ({'code_challenge': None}, 'invalid_request'),
                               ({'response_type': 'token'}, 'unsupported_response_type'),
                               ({'resource': 'https://other.example/mcp'}, 'invalid_target')):
            status, headers, _ = client.consent(**changes)
            answer = parse_qs(urlsplit(headers['Location']).query)
            self.assertEqual((status, answer['error'], answer['iss'], answer['state']),
                             (303, [error], [client.base], ['state & more']))

        # The trial code works once.
        code = self.server.trial_code()
        self.assertEqual(client.consent(trial_code='wrong')[0], 403)
        self.assertEqual(client.consent(trial_code=code)[0], 303)
        self.assertEqual(client.consent(trial_code=code)[0], 403)

    def test_code_exchange(self):
        client = self.server.client()
        client.register()
        code = client.code()
        for changes, error in (({'code_verifier': 'x' * 43}, 'invalid_grant'),
                               ({'code_verifier': None}, 'invalid_grant'),
                               ({'redirect_uri': 'https://client.example/other'}, 'invalid_grant'),
                               ({'client_id': 'nobody'}, 'invalid_grant'),
                               ({'resource': 'https://other.example/mcp'}, 'invalid_target'),
                               ({'grant_type': 'password'}, 'unsupported_grant_type')):
            status, answer = client.exchange(code, **changes)
            self.assertEqual((status, answer['error']), (400, error), changes)
        self.assertEqual(client.exchange(code)[0], 200)
        self.assertEqual(client.rpc('tools/list')[0], 200)
        # A replayed code is refused and ends the grant it made.
        self.assertEqual(client.exchange(code)[1]['error'], 'invalid_grant')
        self.assertEqual(client.rpc('tools/list')[0], 401)

    def test_redirect_uri_may_be_left_out(self):
        client = self.server.client()
        other = 'https://client.example/other'
        client.register()
        # With one address registered, /authorize falls back to it, page and form alike.
        status, _, page = client.http('GET', '/authorize?' + urlencode(client.request(redirect_uri=None)))
        self.assertEqual(status, 200)
        self.assertIn(CALLBACK, page)
        status, headers, _ = client.consent(redirect_uri=None)
        self.assertEqual((status, headers['Location'].split('?')[0]), (303, CALLBACK))
        # /token may leave it out whether or not /authorize named it; a named one must match.
        for asked in (None, CALLBACK):
            code = client.code(redirect_uri=asked)
            for wrong in (other, CALLBACK + '/', ''):
                status, answer = client.exchange(code, redirect_uri=wrong)
                self.assertEqual((status, answer['error']), (400, 'invalid_grant'), (asked, wrong))
            self.assertEqual(client.exchange(code, redirect_uri=None)[0], 200, asked)
            self.assertEqual(client.exchange(client.code(redirect_uri=asked))[0], 200, asked)
        # An empty address is not a missing one, and two registered leave nothing to fall back to.
        self.assertEqual(client.consent(redirect_uri='')[0], 400)
        client.register(redirect_uris=[CALLBACK, other])
        status, headers, _ = client.consent(redirect_uri=None)
        self.assertEqual((status, headers['Location']), (400, None))

    def test_bearer_only_in_the_header(self):
        client = self.server.client().sign_in()
        token = client.tokens['access_token']
        body = json.dumps({'jsonrpc': '2.0', 'id': 1, 'method': 'tools/list'})
        self.assertEqual(client.http('POST', '/mcp?access_token=' + token, body)[0], 401)
        self.assertEqual(client.http('POST', '/mcp', body, {'Authorization': 'Basic ' + token})[0], 401)
        self.assertEqual(client.post(body, token='made-up')[0], 401)
        self.assertEqual(client.rpc('tools/list', Origin='https://evil.example')[0], 403)
        self.assertEqual(client.rpc('tools/list', Origin='https://claude.ai')[0], 200)

    def test_two_renewals_at_once_get_one_pair(self):
        client = self.server.client().sign_in()
        old, answers = client.tokens['refresh_token'], []
        threads = [threading.Thread(target=lambda: answers.append(client.renew(old))) for _ in range(8)]
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join()
        self.assertEqual({status for status, _ in answers}, {200})
        self.assertEqual(len({answer['refresh_token'] for _, answer in answers}), 1)
        self.assertEqual(len(self.events('oauth.renewed')), 1)
        self.assertEqual(client.rpc('tools/list')[0], 200)
        self.assertEqual(client.renew()[0], 200)


class Protocol(WithServer):
    def modern(self, client, method, params=None, **headers):
        meta = {'io.modelcontextprotocol/protocolVersion': '2026-07-28',
                'io.modelcontextprotocol/clientCapabilities': {}}
        return client.rpc(method, {**(params or {}), '_meta': meta},
                          **{'MCP-Protocol-Version': '2026-07-28', 'Mcp-Method': method, **headers})

    def test_both_generations_of_client(self):
        client = self.server.client().sign_in()
        self.assertEqual(client.rpc('initialize', {'protocolVersion': '1999-01-01'})[2]
                         ['result']['protocolVersion'], '2025-11-25')
        self.assertEqual(client.post({'jsonrpc': '2.0', 'method': 'notifications/initialized'})[0::2], (202, None))
        self.assertEqual(client.rpc('ping')[2]['result'], {})
        status, _, answer = client.rpc('nothing')
        self.assertEqual((status, answer['error']['code']), (200, -32601))
        self.assertEqual(client.rpc('tools/call', {'name': 'nothing'})[2]['error']['code'], -32602)
        self.assertNotIn('resultType', client.rpc('tools/list')[2]['result'])

        found = self.modern(client, 'server/discover')[2]['result']
        self.assertEqual((found['resultType'], found['supportedVersions'][0]), ('complete', '2026-07-28'))
        listed = self.modern(client, 'tools/list')[2]['result']
        self.assertEqual((listed['ttlMs'], listed['cacheScope'], len(listed['tools'])), (0, 'private', 2))
        call = {'name': 'list_sample_board', 'arguments': {}}
        for name in ('list_sample_board', '=?base64?bGlzdF9zYW1wbGVfYm9hcmQ=?='):
            status, _, answer = self.modern(client, 'tools/call', call, **{'Mcp-Name': name})
            self.assertEqual((status, answer['result']['resultType']), (200, 'complete'))
        for headers in ({}, {'Mcp-Name': 'create_sample_ticket'},
                        {'Mcp-Name': 'list_sample_board', 'MCP-Protocol-Version': '2025-11-25'}):
            status, _, answer = self.modern(client, 'tools/call', call, **headers)
            self.assertEqual((status, answer['error']['code']), (400, -32020), headers)
        status, _, answer = self.modern(client, 'nothing')
        self.assertEqual((status, answer['error']['code']), (404, -32601))
        status, _, answer = client.rpc('tools/list', **{'MCP-Protocol-Version': '1900-01-01'})
        self.assertEqual((status, answer['error']['code'], answer['error']['data']['requested']),
                         (400, -32022, '1900-01-01'))

    def test_bodies_and_methods(self):
        client = self.server.client().sign_in()
        self.assertEqual(client.http('GET', '/mcp')[0], 405)
        self.assertEqual(client.http('DELETE', '/mcp')[0], 405)
        self.assertEqual(client.post('{')[2]['error']['code'], -32700)
        self.assertEqual(client.post('[]')[0], 400)
        self.assertEqual(client.post('x' * (trial_module.MAX_BODY + 1))[0], 413)
        # A tunnel may pass a body on in chunks.
        body = json.dumps({'jsonrpc': '2.0', 'id': 7, 'method': 'ping'}).encode()
        status, _, answer = client.http('POST', '/mcp', iter([body[:9], body[9:]]), {
            'Authorization': 'Bearer ' + client.tokens['access_token']})
        self.assertEqual((status, json.loads(answer)['id']), (200, 7))
        for arguments in ({}, {'title': ' ', 'description': ''}, {'title': 'a', 'description': 1},
                          {'title': 'a', 'description': '', 'operation_id': ''},
                          {'title': 'a', 'description': '', 'column': 'DONE'}):
            self.assertTrue(client.call('create_sample_ticket', **arguments)[1], arguments)


class Clocked(unittest.TestCase):
    """What only a clock or a moved address shows, over HTTP to a server in this process."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix='mcp-trial-')
        self.addCleanup(folder.cleanup)
        self.now = 1_000_000.0
        with contextlib.redirect_stdout(io.StringIO()):
            self.trial = trial_module.Trial(folder.name, clock=lambda: self.now)
        self.addCleanup(os.close, self.trial.log_fd)
        self.trial.log = lambda event, **fields: trial_module.append_event(self.trial.log_fd, event, **fields)
        self.trial.new_trial_code = lambda: None
        server = trial_module.Server(0, self.trial)
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        self.addCleanup(lambda: (server.shutdown(), thread.join(), server.server_close()))
        self.client = Client(self.trial.base, lambda: self.trial.trial_code)

    def test_code_lives_sixty_seconds(self):
        self.client.register()
        code = self.client.code()
        self.now += 60
        self.assertEqual(self.client.exchange(code)[1]['error'], 'invalid_grant')
        code = self.client.code()
        self.now += 59
        self.assertEqual(self.client.exchange(code)[0], 200)

    def test_access_token_lives_five_minutes(self):
        self.client.sign_in()
        self.assertEqual(self.client.tokens['expires_in'], 300)
        self.now += 299
        self.assertEqual(self.client.rpc('ping')[0], 200)
        self.now += 1
        self.assertEqual(self.client.rpc('ping')[0], 401)

    def test_a_token_for_another_resource_is_refused(self):
        self.client.sign_in()
        self.trial.access[self.client.tokens['access_token']]['audience'] = 'https://other.example/mcp'
        status, headers, _ = self.client.rpc('ping')
        self.assertEqual(status, 401)
        self.assertIn('wrong audience', headers['WWW-Authenticate'])

    def test_lost_renewal_answer(self):
        self.client.sign_in()
        old = self.client.tokens['refresh_token']
        lost = self.client.renew(old)[1]
        self.now += 30
        status, again = self.client.renew(old)
        self.assertEqual((status, again['refresh_token'], again['expires_in']),
                         (200, lost['refresh_token'], 270))
        self.now += 1
        self.assertEqual(self.client.renew(old)[1]['error'], 'invalid_grant')
        self.assertEqual(self.client.renew(lost['refresh_token'])[1]['error'], 'invalid_grant')
        self.client.sign_in()
        self.assertEqual(self.client.rpc('ping')[0], 200)

    def test_a_repeated_renewal_never_hands_out_an_expired_token(self):
        self.trial.access_ttl = 4
        self.client.sign_in()
        old = self.client.tokens['refresh_token']
        self.client.renew(old)
        self.now += 3
        status, again = self.client.renew(old)
        self.assertEqual((status, again['expires_in']), (200, 1))
        self.assertEqual(self.client.rpc('ping')[0], 200)
        self.now += 2  # within the 30 second grace, past the pair's 4 seconds
        status, answer = self.client.renew(old)
        self.assertEqual((status, answer['error']), (400, 'invalid_grant'))
        self.client.sign_in()
        self.assertEqual(self.client.rpc('ping')[0], 200)

    def test_same_content_is_one_ticket_for_a_day(self):
        self.client.sign_in()

        def write(**more):
            answer = json.loads(self.client.call('create_sample_ticket', title='A', description='B', **more)[0])
            return answer['outcome'], answer['ticket']['key']
        self.assertEqual(write(), ('created', 'SAMPLE-4'))
        self.assertEqual(write(operation_id='x'), ('duplicate', 'SAMPLE-4'))
        self.assertEqual(write(operation_id='x'), ('duplicate', 'SAMPLE-4'))
        self.assertTrue(self.client.call('create_sample_ticket', title='C', description='', operation_id='x')[1])
        self.now += trial_module.DAY
        self.client.renew()
        self.assertEqual(write(), ('created', 'SAMPLE-5'))


class Score(unittest.TestCase):
    AT = {'at': '2026-01-01T00:00:00.000+00:00'}

    def verdicts(self, *events):
        report, _ = trial_module.score(
            [{**self.AT, **e} for e in (self.STARTED, self.mark('duet-chat'), *events)])
        section = report.split('Duet chat:')[1].split('Duet unattended')[0]
        return ''.join('P' if v == 'PASS' else 'F' for v in re.findall(r'^  (PASS|FAIL)  ', section, re.M))

    @staticmethod
    def mark(surface):
        return {'event': 'phase', 'surface': surface}

    @staticmethod
    def call(outcome, generation=0, grant='g', **fields):
        return {'event': 'mcp.tool_call', 'outcome': outcome, 'grant': grant,
                'generation': generation, 'ticket': 'SAMPLE-4', **fields}

    STARTED = {'event': 'server.started'}
    RENEWED = {'event': 'oauth.renewed', 'grant': 'g', 'generation': 1, 'after_expiry': True}

    def test_each_criterion_fails_alone(self):
        listed, written = self.call('listed', marker='TRIAL-1'), self.call('created', 1)
        self.assertEqual(self.verdicts(), 'FFFF')
        self.assertEqual(self.verdicts({'event': 'mcp.tools_list', 'grant': 'g'}), 'FFFF')
        self.assertEqual(self.verdicts(self.call('refused')), 'FFFF')
        self.assertEqual(self.verdicts(self.RENEWED, written), 'PFPP')
        self.assertEqual(self.verdicts(listed, written), 'PPFF')
        self.assertEqual(self.verdicts(listed, self.RENEWED), 'PPPF')
        self.assertEqual(self.verdicts(listed, self.RENEWED, written), 'PPPP')
        self.assertEqual(self.verdicts(listed, self.RENEWED, written, written), 'PPPF')
        self.assertEqual(self.verdicts(listed, self.RENEWED, written, self.call('duplicate', 1)), 'PPPP')
        # A write with the token from before the renewal, or on another sign-in, proves nothing.
        self.assertEqual(self.verdicts(listed, self.RENEWED, self.call('created', 0)), 'PPPF')
        self.assertEqual(self.verdicts(listed, self.RENEWED, self.call('created', 1, 'other')), 'PPPF')

    def test_any_second_ticket_in_the_phase_fails(self):
        listed, written = self.call('listed', marker='TRIAL-1'), self.call('created', 1)
        fresh = self.call('created', 0, 'fresh sign-in', ticket='SAMPLE-5')
        early = self.call('created', 0, ticket='SAMPLE-5')
        self.assertEqual(self.verdicts(listed, self.RENEWED, written, fresh), 'PPPF')
        self.assertEqual(self.verdicts(listed, fresh, self.RENEWED, written), 'PPPF')
        self.assertEqual(self.verdicts(listed, early, self.RENEWED, written), 'PPPF')
        retries = (self.call('replayed', 1), self.call('duplicate', 0, 'fresh sign-in'), self.call('refused', 1))
        self.assertEqual(self.verdicts(listed, self.RENEWED, written, *retries), 'PPPP')

    def test_a_new_mark_starts_over(self):
        full = (self.call('listed', marker='TRIAL-1'), self.RENEWED, self.call('created', 1))
        self.assertEqual(self.verdicts(*full, self.mark('duet-chat')), 'FFFF')
        self.assertEqual(self.verdicts(self.mark('duet-routine'), *full), 'FFFF')
        self.assertEqual(self.verdicts(*full, self.mark('duet-routine')), 'PPPP')

    def test_only_the_latest_server_run_is_scored(self):
        full = [e for surface in SURFACES for e in (
            self.mark(surface), self.call('listed', marker='TRIAL-1'), self.RENEWED, self.call('created', 1))]

        def score(*events):
            return trial_module.score([{**self.AT, **e} for e in events])
        self.assertTrue(score(self.STARTED, *full)[1])
        report, passed = score(self.STARTED, *full, self.STARTED)
        self.assertEqual((passed, report.count('NOT RUN')), (False, 3))
        # Marking one phase again brings nothing back for the others.
        report, passed = score(self.STARTED, *full, self.STARTED, *full[:4])
        self.assertEqual((passed, report.count('NOT RUN'), report.count('  PASS  ')), (False, 2, 4))
        self.assertTrue(score(self.STARTED, self.STARTED, *full)[1])
        self.assertEqual(score(*full)[0].count('NOT RUN'), 3)

    def test_an_empty_log(self):
        with tempfile.TemporaryDirectory() as folder:
            result = command(folder, '--score')
        self.assertEqual((result.returncode, result.stdout.count('NOT RUN')), (1, 3))


class Tunnel(unittest.TestCase):
    def test_the_tunnel_address_is_the_server_address(self):
        with tempfile.TemporaryDirectory() as folder:
            program = Path(folder) / 'cloudflared'
            program.write_text('#!/bin/sh\necho "$@" $$ > "$0.ran"\n'
                               'echo "INF |  https://made-up-words.trycloudflare.com  |" >&2\nexec sleep 60\n')
            program.chmod(0o755)
            env = {**os.environ, 'PATH': f'{folder}:{os.environ["PATH"]}'}
            server = Process(folder, '--tunnel', env=env)
            try:
                self.assertEqual(server.printed('MCP URL:'), 'https://made-up-words.trycloudflare.com/mcp')
            finally:
                server.stop()
            *arguments, pid = (Path(folder) / 'cloudflared.ran').read_text().split()
            self.assertRegex(' '.join(arguments), r'^tunnel --no-autoupdate --url http://127\.0\.0\.1:\d+$')
            with self.assertRaises(ProcessLookupError):
                os.kill(int(pid), 0)
            self.assertNotIn('The tunnel ended', ''.join(server.lines))


if __name__ == '__main__':
    unittest.main()
