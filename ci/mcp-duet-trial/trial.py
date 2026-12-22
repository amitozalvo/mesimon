#!/usr/bin/env python3
"""Throwaway OAuth 2.1 + MCP Streamable HTTP server on a made-up board.

It answers one question: can an assistant sign in to a remote MCP server, call its tools,
renew its token and write exactly once, in a chat and in an unattended run? It holds no
mesimon data and imports nothing of mesimon. README.md has the steps.

Protocol: https://modelcontextprotocol.io/specification/latest/basic/authorization
          https://modelcontextprotocol.io/specification/latest/basic/transports/streamable-http
Client:   https://claude.com/docs/connectors/building/authentication
"""
from __future__ import annotations

import argparse
import base64
import binascii
import contextlib
import hashlib
import hmac
import html
import json
import os
import re
import secrets
import shutil
import signal
import socketserver
import subprocess
import sys
import tempfile
import threading
import time
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit

SURFACES = {
    'claude-control': 'Claude control',
    'duet-chat': 'Duet chat',
    'duet-routine': 'Duet unattended routine',
}
MODERN = '2026-07-28'
LEGACY = ('2025-11-25', '2025-06-18', '2025-03-26')
SERVER_INFO = {'name': 'mesimon-sample-board-trial', 'version': '1'}
SCOPE = 'sample_board'
CODE_TTL = 60
DAY = 24 * 60 * 60
MAX_BODY = 64 * 1024
MAX_CLIENTS = 1000
LOG_NAME = 'trial.jsonl'

SAMPLE_TICKETS = (
    ('SAMPLE-1', 'Water the office plants', 'TODO'),
    ('SAMPLE-2', 'Pick a name for the paper boat', 'IN PROGRESS'),
    ('SAMPLE-3', 'Count the blue marbles', 'DONE'),
)
TOOLS = [
    {
        'name': 'list_sample_board',
        'title': 'List the sample board',
        'description': 'Returns the tickets of a made-up sample board, and a marker that is '
                       'new on every call.',
        'inputSchema': {'type': 'object', 'properties': {}, 'additionalProperties': False},
        'annotations': {'readOnlyHint': True, 'openWorldHint': False},
    },
    {
        'name': 'create_sample_ticket',
        'title': 'Create a sample ticket',
        'description': 'Creates a ticket on the made-up sample board. A repeat with the same '
                       'operation_id, or with the same title and description within a day, '
                       'returns the first ticket and writes nothing.',
        'inputSchema': {
            'type': 'object',
            'properties': {
                'title': {'type': 'string', 'minLength': 1, 'maxLength': 200},
                'description': {'type': 'string', 'maxLength': 4000},
                'operation_id': {
                    'type': 'string', 'minLength': 1, 'maxLength': 128,
                    'description': 'Optional. Names this one write, so a retry is safe.',
                },
            },
            'required': ['title', 'description'],
            'additionalProperties': False,
        },
        'annotations': {'readOnlyHint': False, 'destructiveHint': False,
                        'idempotentHint': True, 'openWorldHint': False},
    },
]


class OAuthError(Exception):
    """An OAuth refusal: `error` is the RFC 6749 code."""

    def __init__(self, error, description, status=400):
        super().__init__(description)
        self.error, self.description, self.status = error, description, status


class PageError(Exception):
    """An authorization request too broken to redirect anywhere."""


class RpcError(Exception):
    def __init__(self, code, message, status=200, data=None):
        super().__init__(message)
        self.code, self.message, self.status, self.data = code, message, status, data


class ToolRefusal(Exception):
    """Words for the assistant, as a tool result with isError."""


# ---- the log -----------------------------------------------------------------------------

def open_log(state_dir):
    state_dir = Path(state_dir)
    state_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
    if state_dir.stat().st_uid != os.getuid():
        raise SystemExit(f'{state_dir} belongs to another user; pass --state-dir')
    return os.open(state_dir / LOG_NAME, os.O_WRONLY | os.O_APPEND | os.O_CREAT, 0o600)


def append_event(fd, event, **fields):
    """One write per line: the server and `--phase` append to the same file."""
    now = datetime.now(timezone.utc).isoformat(timespec='milliseconds')
    line = json.dumps({'at': now, 'event': event, **fields}) + '\n'
    os.write(fd, line.encode())


def read_events(state_dir):
    path = Path(state_dir) / LOG_NAME
    if not path.exists():
        return []
    events = []
    for line in path.read_text().splitlines():
        with contextlib.suppress(json.JSONDecodeError):  # a line cut short by a crash
            events.append(json.loads(line))
    return events


def plain(text, limit=120):
    """Client-supplied text made safe for a terminal."""
    return ''.join(c if ' ' <= c <= '~' else '?' for c in str(text))[:limit]


# ---- the state ---------------------------------------------------------------------------

class Trial:
    """OAuth and board state, in memory. One lock covers every change and its log line."""

    def __init__(self, state_dir, access_ttl=300.0, refresh_grace=30.0, clock=time.time):
        self.access_ttl, self.refresh_grace, self.clock = access_ttl, refresh_grace, clock
        self.base = None
        self.lock = threading.RLock()
        self.log_fd = open_log(state_dir)
        self.clients = {}   # client_id -> registration
        self.codes = {}     # authorization code -> what it was issued for
        self.grants = {}    # grant id -> grant
        self.access = {}    # access token -> grant id, generation, audience, expiry
        self.refresh = {}   # every refresh token issued -> grant id, generation
        self.tickets = [dict(key=k, title=t, description='', column=c)
                        for k, t, c in SAMPLE_TICKETS]
        self.operations = {}  # operation_id -> (title, description), the first answer
        self.recent = {}      # (title, description) -> written at, ticket
        self.markers = set()
        self.new_trial_code()

    @property
    def resource(self):
        return self.base + '/mcp'

    def log(self, event, **fields):
        append_event(self.log_fd, event, **fields)
        detail = ' '.join(f'{k}={plain(v)}' for k, v in fields.items()
                          if k in ('tool', 'marker', 'outcome', 'ticket', 'reason',
                                   'generation', 'client_name', 'grant'))
        print(f'{datetime.now():%H:%M:%S}  {event}  {detail}', flush=True)

    def new_trial_code(self):
        self.trial_code = secrets.token_hex(5)
        print(f'Trial code: {self.trial_code}', flush=True)

    # -- registration and consent --

    def register(self, body):
        if not isinstance(body, dict):
            raise OAuthError('invalid_client_metadata', 'The body must be a JSON object.')
        uris = body.get('redirect_uris')
        if not isinstance(uris, list) or not 1 <= len(uris) <= 10:
            raise OAuthError('invalid_redirect_uri', 'redirect_uris must list 1 to 10 URIs.')
        if not all(redirect_uri_allowed(uri) for uri in uris):
            raise OAuthError('invalid_redirect_uri',
                             'A redirect URI is https, or http on this machine, with no fragment.')
        name = body.get('client_name')
        with self.lock:
            if len(self.clients) >= MAX_CLIENTS:
                raise OAuthError('temporarily_unavailable', 'Too many registrations.', 503)
            client = {
                'client_id': 'trial-' + secrets.token_urlsafe(16),
                'client_id_issued_at': int(self.clock()),
                'client_name': name[:200] if isinstance(name, str) else 'unnamed client',
                'redirect_uris': uris,
                'grant_types': ['authorization_code', 'refresh_token'],
                'response_types': ['code'],
                'token_endpoint_auth_method': 'none',
            }
            self.log('oauth.registered', client_id=client['client_id'],
                     client_name=client['client_name'], redirect_uris=uris)
            self.clients[client['client_id']] = client
        return client

    def check_authorization(self, params):
        """The client of a valid request, whose redirect URI is filled in if it was left out.
        PageError before that URI is trusted, OAuthError (sent to it) after."""
        client = self.clients.get(params.get('client_id'))
        if client is None:
            raise PageError('This client is not registered here. Remove the connector and add it again.')
        if len(client['redirect_uris']) == 1:  # OAuth 2.1: the only one may be left out
            params.setdefault('redirect_uri', client['redirect_uris'][0])
        if params.get('redirect_uri') not in client['redirect_uris']:
            raise PageError('The redirect address is not one this client registered.')
        if params.get('response_type') != 'code':
            raise OAuthError('unsupported_response_type', 'response_type must be code.')
        if (params.get('code_challenge_method') != 'S256'
                or not re.fullmatch(r'[A-Za-z0-9_-]{43}', params.get('code_challenge', ''))):
            raise OAuthError('invalid_request', 'PKCE with S256 is required.')
        self.check_resource(params)
        return client

    def check_resource(self, params):
        # A client that names no resource gets this server's: there is no other one here.
        if params.get('resource', self.resource) != self.resource:
            raise OAuthError('invalid_target', f'The resource here is {self.resource}')

    def approve(self, params, entered):
        """An authorization code, or None for a wrong trial code."""
        with self.lock:
            client = self.check_authorization(params)
            if not hmac.compare_digest(entered.strip().lower().encode(), self.trial_code.encode()):
                self.log('oauth.consent_refused', client_id=client['client_id'],
                         reason='wrong trial code')
                return None
            code = secrets.token_urlsafe(32)
            self.log('oauth.consented', client_id=client['client_id'],
                     client_name=client['client_name'], resource_sent='resource' in params)
            self.codes[code] = dict(
                client_id=client['client_id'], redirect_uri=params['redirect_uri'],
                challenge=params['code_challenge'], expires=self.clock() + CODE_TTL, grant=None)
            self.new_trial_code()
            return code

    # -- tokens --

    def token(self, params):
        self.check_resource(params)
        kind = params.get('grant_type')
        if kind == 'authorization_code':
            return self.exchange_code(params)
        if kind == 'refresh_token':
            return self.renew(params)
        raise OAuthError('unsupported_grant_type', 'Use authorization_code or refresh_token.')

    def exchange_code(self, params):
        with self.lock:
            code = self.codes.get(params.get('code'))
            if code is None or code['client_id'] != params.get('client_id'):
                raise OAuthError('invalid_grant', 'Unknown authorization code.')
            if code['grant']:
                self.revoke(code['grant'], 'authorization code replayed')
                raise OAuthError('invalid_grant', 'The authorization code was already used.')
            if self.clock() >= code['expires']:
                raise OAuthError('invalid_grant', 'The authorization code expired.')
            # OAuth 2.1 leaves it out of this request; a client that sends it must match.
            if params.get('redirect_uri', code['redirect_uri']) != code['redirect_uri']:
                raise OAuthError('invalid_grant', 'redirect_uri does not match.')
            verifier = params.get('code_verifier', '')
            if (not re.fullmatch(r'[A-Za-z0-9._~-]{43,128}', verifier)
                    or not hmac.compare_digest(s256(verifier), code['challenge'])):
                raise OAuthError('invalid_grant', 'The PKCE verifier does not match.')
            grant = dict(id='grant-' + secrets.token_hex(4), client_id=code['client_id'],
                         generation=-1, revoked=False, response=None, issued=0.0)
            response = self.issue(grant, 'oauth.granted')
            code['grant'] = grant['id']
            return response

    def renew(self, params):
        with self.lock:
            known = self.refresh.get(params.get('refresh_token'))
            grant = self.grants[known['grant']] if known else None
            if grant is None or grant['revoked'] or grant['client_id'] != params.get('client_id'):
                raise OAuthError('invalid_grant', 'Unknown or revoked refresh token. Sign in again.')
            now = self.clock()
            if known['generation'] == grant['generation']:
                current = self.access[grant['response']['access_token']]
                return self.issue(grant, 'oauth.renewed', after_expiry=now >= current['expires'])
            left = int(self.access[grant['response']['access_token']]['expires'] - now)
            if (known['generation'] == grant['generation'] - 1
                    and now - grant['issued'] <= self.refresh_grace and left > 0):
                # The answer to that renewal was lost, or two workers renewed at once: the
                # same pair again, so the client never holds two live lines of tokens. The
                # grace ends with the pair's access token, which would be refused on arrival.
                self.log('oauth.renewal_repeated', grant=grant['id'],
                         generation=grant['generation'])
                return {**grant['response'], 'expires_in': left}
            self.revoke(grant['id'], 'refresh token replayed')
            raise OAuthError('invalid_grant', 'The refresh token was already used. Sign in again.')

    def issue(self, grant, event, **fields):
        """The grant's next token pair. The log line comes first: if it cannot be written,
        the old pair still stands."""
        generation, now = grant['generation'] + 1, self.clock()
        self.log(event, grant=grant['id'], generation=generation,
                 client_id=grant['client_id'],
                 client_name=self.clients[grant['client_id']]['client_name'], **fields)
        response = {
            'access_token': secrets.token_urlsafe(32),
            'token_type': 'Bearer',
            'expires_in': max(1, int(self.access_ttl)),
            'refresh_token': secrets.token_urlsafe(32),
            'scope': f'{SCOPE} offline_access',
        }
        self.access[response['access_token']] = dict(
            grant=grant['id'], generation=generation, audience=self.resource,
            expires=now + self.access_ttl)
        self.refresh[response['refresh_token']] = dict(grant=grant['id'], generation=generation)
        grant.update(generation=generation, response=response, issued=now)
        self.grants[grant['id']] = grant
        return response

    def revoke(self, grant_id, reason):
        if not self.grants[grant_id]['revoked']:
            self.log('oauth.revoked', grant=grant_id, reason=reason)
            self.grants[grant_id]['revoked'] = True

    def authenticate(self, header):
        """(token record, None), or (None, why not)."""
        if not header:
            return None, 'missing'
        scheme, _, token = header.partition(' ')
        with self.lock:
            record = self.access.get(token.strip()) if scheme.lower() == 'bearer' else None
            if record is None:
                return None, 'unknown'
            if self.grants[record['grant']]['revoked']:
                return None, 'revoked'
            if record['audience'] != self.resource:
                return None, 'wrong audience'
            if self.clock() >= record['expires']:
                return None, 'expired'
            return record, None

    # -- tools --

    def call_tool(self, name, arguments, caller):
        """The tool's answer as text. `caller` is what every log line says of the request."""
        tools = {'list_sample_board': self.list_board, 'create_sample_ticket': self.create_ticket}
        if name not in tools:
            raise RpcError(-32602, f'Unknown tool: {plain(name)}')
        with self.lock:
            try:
                answer = tools[name](arguments, caller)
            except ToolRefusal as refusal:
                self.log('mcp.tool_call', tool=name, outcome='refused', reason=str(refusal), **caller)
                raise
        return json.dumps(answer, indent=1)

    def list_board(self, arguments, caller):
        if arguments:
            raise ToolRefusal('list_sample_board takes no arguments.')
        marker = 'TRIAL-' + secrets.token_hex(6)
        self.log('mcp.tool_call', tool='list_sample_board', outcome='listed', marker=marker, **caller)
        self.markers.add(marker)
        return {'marker': marker, 'board': 'Sample board (made-up data)', 'tickets': self.tickets}

    def create_ticket(self, arguments, caller):
        title, description, operation = ticket_arguments(arguments)
        now, content = self.clock(), (title, description)

        def log(outcome, ticket):
            seen = sorted(m for m in self.markers if m in title or m in description)
            self.log('mcp.tool_call', tool='create_sample_ticket', outcome=outcome,
                     ticket=ticket['key'], operation_id=operation, markers_quoted=seen, **caller)

        if operation in self.operations:
            first_content, answer = self.operations[operation]
            if first_content != content:
                raise ToolRefusal(f'operation_id was already used for {answer["ticket"]["key"]} '
                                  'with other content. Nothing was written.')
            log('replayed', answer['ticket'])
            return answer
        written_at, ticket = self.recent.get(content, (None, None))
        if ticket and now - written_at < DAY:
            log('duplicate', ticket)
            answer = {'outcome': 'duplicate', 'ticket': ticket,
                      'message': f'{ticket["key"]} already has this title and description. '
                                 'Nothing was written.'}
        else:
            ticket = dict(key=f'SAMPLE-{len(self.tickets) + 1}', title=title,
                          description=description, column='TODO')
            log('created', ticket)
            self.tickets.append(ticket)
            self.recent[content] = (now, ticket)
            answer = {'outcome': 'created', 'ticket': ticket}
        if operation is not None:
            self.operations[operation] = (content, answer)
        return answer


def ticket_arguments(arguments):
    extra = set(arguments) - {'title', 'description', 'operation_id'}
    if extra:
        raise ToolRefusal(f'Unknown arguments: {plain(", ".join(sorted(extra)))}')
    title, description = arguments.get('title'), arguments.get('description')
    operation = arguments.get('operation_id')
    if not isinstance(title, str) or not title.strip() or len(title) > 200:
        raise ToolRefusal('title must be 1 to 200 characters.')
    if not isinstance(description, str) or len(description) > 4000:
        raise ToolRefusal('description must be a string of at most 4000 characters.')
    if operation is not None and (not isinstance(operation, str) or not 1 <= len(operation) <= 128):
        raise ToolRefusal('operation_id must be 1 to 128 characters.')
    return title.strip(), description.strip(), operation


def s256(verifier):
    return base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b'=').decode()


def redirect_uri_allowed(uri):
    if not isinstance(uri, str) or not re.fullmatch(r'[!-~]{1,2000}', uri) or '#' in uri:
        return False
    try:
        parts = urlsplit(uri)
        host = parts.hostname
    except ValueError:
        return False
    return bool(host) and (parts.scheme == 'https' or (
        parts.scheme == 'http' and host in ('localhost', '127.0.0.1', '::1')))


# ---- MCP ---------------------------------------------------------------------------------

def answer_rpc(trial, message, headers, caller):
    """(HTTP status, JSON body or None) for one authenticated POST."""
    if not isinstance(message, dict) or message.get('jsonrpc') != '2.0':
        return 400, rpc_failure(None, RpcError(-32600, 'One JSON-RPC 2.0 message per POST.'))
    method, identity = message.get('method'), message.get('id')
    if 'id' not in message or (method is None and ('result' in message or 'error' in message)):
        return 202, None  # a notification, or a reply to a request this server never sends
    try:
        if not isinstance(method, str) or isinstance(identity, bool) or not isinstance(identity, (str, int)):
            identity = None
            raise RpcError(-32600, 'A request needs a method and a string or integer id.', 400)
        params = message.get('params', {})
        if not isinstance(params, dict):
            raise RpcError(-32602, 'params must be an object.', 400)
        modern = method != 'initialize' and is_modern(method, params, headers)
        caller = {**caller, 'protocol': MODERN if modern else headers.get('MCP-Protocol-Version') or 'unstated'}
        result = answer_method(trial, method, params, modern, caller)
        if modern:
            result = {'resultType': 'complete', **result,
                      '_meta': {'io.modelcontextprotocol/serverInfo': SERVER_INFO}}
            if method in ('tools/list', 'server/discover'):
                result.update(ttlMs=0, cacheScope='private')
        return 200, {'jsonrpc': '2.0', 'id': identity, 'result': result}
    except RpcError as error:
        return error.status, rpc_failure(identity, error)


def answer_method(trial, method, params, modern, caller):
    if method == 'initialize':
        asked = params.get('protocolVersion')
        trial.log('mcp.initialize', client_info=params.get('clientInfo'), asked_version=asked, **caller)
        return {'protocolVersion': asked if asked in LEGACY else LEGACY[0],
                'capabilities': {'tools': {}}, 'serverInfo': SERVER_INFO}
    if method == 'server/discover' and modern:
        trial.log('mcp.discover', client_info=params['_meta'].get('io.modelcontextprotocol/clientInfo'),
                  **caller)
        return {'supportedVersions': [MODERN, *LEGACY], 'capabilities': {'tools': {}}}
    if method == 'ping':
        return {}
    if method == 'tools/list':
        trial.log('mcp.tools_list', **caller)
        return {'tools': TOOLS}
    if method == 'tools/call':
        arguments = params.get('arguments') or {}
        if not isinstance(arguments, dict):
            raise RpcError(-32602, 'arguments must be an object.')
        try:
            text, failed = trial.call_tool(params.get('name'), arguments, caller), False
        except ToolRefusal as refusal:
            text, failed = str(refusal), True
        return {'content': [{'type': 'text', 'text': text}], 'isError': failed}
    raise RpcError(-32601, f'Method not found: {plain(method)}', 404 if modern else 200)


def is_modern(method, params, headers):
    """Whether a request is of the revision without `initialize`; raises when it is malformed."""
    header = headers.get('MCP-Protocol-Version')
    meta = params.get('_meta')
    version = meta.get('io.modelcontextprotocol/protocolVersion') if isinstance(meta, dict) else None
    if version is None and (header is None or header in LEGACY):
        return False
    asked = header if version is None else version
    if asked != MODERN:
        raise RpcError(-32022, 'Unsupported protocol version', 400,
                       {'supported': [MODERN, *LEGACY], 'requested': asked})
    expected = {'MCP-Protocol-Version': version, 'Mcp-Method': method}
    if method == 'tools/call':
        expected['Mcp-Name'] = params.get('name')
    for name, value in expected.items():
        if value is None or decoded_header(headers.get(name)) != value:
            raise RpcError(-32020, f'Header mismatch: {name} does not match the body', 400)
    return True


def decoded_header(value):
    wrapped = re.fullmatch(r'=\?base64\?(.*)\?=', value or '')
    if not wrapped:
        return value
    try:
        return base64.b64decode(wrapped[1], validate=True).decode()
    except (binascii.Error, UnicodeDecodeError):
        return None


def rpc_failure(identity, error):
    body = {'code': error.code, 'message': error.message}
    if error.data is not None:
        body['data'] = error.data
    failure = {'jsonrpc': '2.0', 'error': body}
    if identity is not None:
        failure['id'] = identity
    return failure


# ---- HTTP --------------------------------------------------------------------------------

PAGE = '''<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width"><title>mesimon sample board trial</title>
<style>body{font:16px/1.5 system-ui;max-width:34rem;margin:3rem auto;padding:0 1rem}
dd{margin:0 0 1rem;overflow-wrap:anywhere;font-weight:600}input,button{font:inherit;padding:.5rem}
.no{color:#b00020}</style><h1>mesimon sample board trial</h1>%s</html>'''


class Handler(BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'
    timeout = 120  # longer than a tunnel keeps an idle connection, so it never reuses a closed one

    @property
    def trial(self):
        return self.server.trial

    def log_message(self, *_):
        pass

    def do_GET(self):
        url = urlsplit(self.path)
        base = self.trial.base
        if url.path in ('/.well-known/oauth-protected-resource', '/.well-known/oauth-protected-resource/mcp'):
            self.send_json(200, {
                'resource': self.trial.resource, 'authorization_servers': [base],
                'scopes_supported': [SCOPE], 'bearer_methods_supported': ['header'],
                'resource_name': 'mesimon sample board trial'})
        elif url.path == '/.well-known/oauth-authorization-server':
            self.send_json(200, {
                'issuer': base,
                'authorization_endpoint': base + '/authorize',
                'token_endpoint': base + '/token',
                'registration_endpoint': base + '/register',
                'response_types_supported': ['code'],
                'grant_types_supported': ['authorization_code', 'refresh_token'],
                'code_challenge_methods_supported': ['S256'],
                'token_endpoint_auth_methods_supported': ['none'],
                'scopes_supported': [SCOPE, 'offline_access'],
                'authorization_response_iss_parameter_supported': True})
        elif url.path == '/authorize':
            self.authorize(url.query, posted=False)
        elif url.path == '/mcp':
            self.send_json(405, {'error': 'POST only'}, {'Allow': 'POST'})
        else:
            self.send_json(404, {'error': 'not found'})

    def do_DELETE(self):
        self.read_body()
        self.send_json(405, {'error': 'POST only'}, {'Allow': 'POST'})

    def do_POST(self):
        body = self.read_body()
        if body is None:
            self.close_connection = True
            return self.send_json(413, {'error': 'body too large or malformed'})
        path = urlsplit(self.path).path
        if path == '/mcp':
            return self.mcp(body)
        if path == '/authorize':
            return self.authorize(body.decode('utf-8', 'replace'), posted=True)
        try:
            if path == '/register':
                self.send_json(201, self.trial.register(parse_json(body)))
            elif path == '/token':
                self.send_json(200, self.trial.token(form_fields(body.decode('utf-8', 'replace'))))
            else:
                self.send_json(404, {'error': 'not found'})
        except OAuthError as error:
            self.trial.log('oauth.refused', endpoint=path, error=error.error, reason=error.description)
            self.send_json(error.status, {'error': error.error, 'error_description': error.description})

    def authorize(self, encoded, posted):
        trial = self.trial
        try:
            params = form_fields(encoded)
            entered = params.pop('trial_code', '')
            try:
                client = trial.check_authorization(params)
                code = trial.approve(params, entered) if posted else None
            except OAuthError as error:
                return self.redirect(params, error=error.error, error_description=error.description)
        except OAuthError as error:  # the query itself did not parse
            return self.send_page(400, f'<p class="no">{html.escape(error.description)}</p>')
        except PageError as error:
            return self.send_page(400, f'<p class="no">{html.escape(str(error))}</p>')
        if code:
            return self.redirect(params, code=code)
        hidden = ''.join(f'<input type="hidden" name="{html.escape(k)}" value="{html.escape(v)}">'
                         for k, v in params.items())
        wrong = '<p class="no">That is not the current trial code.</p>' if posted else ''
        self.send_page(403 if posted else 200, f'''
<p>A client asks to read and write a made-up sample board. No mesimon data is here.</p>
<dl><dt>It calls itself</dt><dd>{html.escape(client['client_name'])}</dd>
<dt>You will be sent to</dt><dd>{html.escape(params['redirect_uri'])}</dd></dl>{wrong}
<form method="post" action="/authorize">{hidden}
<label>Trial code, from the terminal<br><input name="trial_code" autocomplete="off" autofocus required></label>
<button>Allow</button></form>''')

    def redirect(self, params, **answer):
        if 'state' in params:
            answer['state'] = params['state']
        target = params['redirect_uri']
        separator = '&' if urlsplit(target).query else '?'
        self.send_bytes(303, b'', 'text/plain', {
            'Location': target + separator + urlencode({**answer, 'iss': self.trial.base})})

    def mcp(self, body):
        trial = self.trial
        origin = self.headers.get('Origin')
        if origin and origin not in (trial.base, 'https://claude.ai', 'https://claude.com'):
            trial.log('mcp.refused', reason='origin', origin=origin[:200])
            return self.send_json(403, {'error': 'origin not allowed'})
        agent = (self.headers.get('User-Agent') or '')[:200]
        record, problem = trial.authenticate(self.headers.get('Authorization'))
        if record is None:
            trial.log('mcp.unauthorized', reason=problem, user_agent=agent)
            challenge = f'Bearer resource_metadata="{trial.base}/.well-known/oauth-protected-resource", scope="{SCOPE}"'
            if problem != 'missing':
                challenge += f', error="invalid_token", error_description="{problem}"'
            return self.send_json(401, {'error': 'invalid_token', 'error_description': problem},
                                  {'WWW-Authenticate': challenge})
        try:
            message = parse_json(body)
        except OAuthError:
            return self.send_json(400, rpc_failure(None, RpcError(-32700, 'Parse error')))
        caller = dict(grant=record['grant'], generation=record['generation'], user_agent=agent)
        status, answer = answer_rpc(trial, message, self.headers, caller)
        if answer is None:
            return self.send_bytes(status, b'', None)
        self.send_json(status, answer)

    # -- plumbing --

    def read_body(self):
        """The body, read whole so the connection can be reused; None when it is refused."""
        try:
            if 'chunked' in (self.headers.get('Transfer-Encoding') or '').lower():
                body = b''
                while size := int(self.rfile.readline(100).split(b';')[0], 16):
                    if size < 0 or len(body) + size > MAX_BODY:
                        return None
                    body += self.rfile.read(size)
                    self.rfile.readline(3)
                while self.rfile.readline(1000).strip():
                    pass
                return body
            length = int(self.headers.get('Content-Length') or 0)
            return self.rfile.read(length) if 0 <= length <= MAX_BODY else None
        except ValueError:
            return None

    def send_json(self, status, value, headers=None):
        self.send_bytes(status, json.dumps(value).encode(), 'application/json', headers)

    def send_page(self, status, content):
        self.send_bytes(status, (PAGE % content).encode('utf-8', 'replace'), 'text/html; charset=utf-8', {
            # No form-action: browsers apply it to the redirect after the form too.
            'Content-Security-Policy': "default-src 'none'; style-src 'unsafe-inline'; "
                                       "base-uri 'none'; frame-ancestors 'none'",
            'X-Frame-Options': 'DENY', 'Referrer-Policy': 'no-referrer'})

    def send_bytes(self, status, body, content_type, headers=None):
        self.send_response(status)
        if content_type:
            self.send_header('Content-Type', content_type)
        self.send_header('Content-Length', str(len(body)))
        self.send_header('Cache-Control', 'no-store')
        self.send_header('X-Content-Type-Options', 'nosniff')
        for name, value in (headers or {}).items():
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(body)


def parse_json(body):
    try:
        return json.loads(body)
    except (ValueError, RecursionError):
        raise OAuthError('invalid_request', 'The body is not JSON.') from None


def form_fields(encoded):
    try:
        fields = parse_qs(encoded, keep_blank_values=True, max_num_fields=50)
    except ValueError:
        raise OAuthError('invalid_request', 'The form does not parse.') from None
    if any(len(values) > 1 for values in fields.values()):
        raise OAuthError('invalid_request', 'A parameter is repeated.')
    return {name: values[0] for name, values in fields.items()}


class Server(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, port, trial):
        super().__init__(('127.0.0.1', port), Handler)
        self.trial = trial
        trial.base = f'http://127.0.0.1:{self.server_port}'

    def server_bind(self):
        # HTTPServer's own looks the machine's name up, which can take half a minute.
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address[:2]

    def handle_error(self, request, client_address):
        if not isinstance(sys.exc_info()[1], (ConnectionError, TimeoutError)):
            super().handle_error(request, client_address)


# ---- the score ---------------------------------------------------------------------------

def score(events):
    """(report, whether every surface passed all four). Only the latest server run counts.
    A surface is scored on its latest `--phase` mark, up to the next mark of any surface."""
    phases, current, started = {}, None, None
    for event in events:
        if event['event'] == 'server.started':
            phases, current, started = {}, None, event
        elif started is None:
            continue
        elif event['event'] == 'phase':
            current = phases[event['surface']] = [event]
        elif current is not None:
            current.append(event)
    run = f'started {local_time(started)}' if started else 'none in this log'
    lines, passed_all = [f'Server run: {run}', ''], True
    for surface, title in SURFACES.items():
        if surface not in phases:
            lines += [f'{title}: NOT RUN (no --phase {surface} mark)', '']
            passed_all = False
            continue
        mark, *seen = phases[surface]
        checks = score_phase(seen)
        passed = all(ok for ok, _ in checks)
        passed_all = passed_all and passed
        lines.append(f'{title}: {"PASS" if passed else "FAIL"}  (marked {local_time(mark)})')
        lines += [f'  {"PASS" if ok else "FAIL"}  {number}. {text}'
                  for number, (ok, text) in enumerate(checks, 1)]
        agents = sorted({plain(e['user_agent']) for e in seen if e.get('user_agent') and 'grant' in e})
        lines += [f'        called by: {agent}' for agent in agents] + ['']
    lines.append(f'Gate: {"PASS" if passed_all else "NOT PASSED"}')
    lines.append('The log cannot see two things: that each marker is the one the assistant showed, '
                 'and that nobody was there for the routine.')
    return '\n'.join(lines), passed_all


def score_phase(events):
    calls = [e for e in events if e['event'] == 'mcp.tool_call' and e['outcome'] != 'refused']
    listed = [e for e in calls if e.get('marker')]
    created = [e for e in calls if e['outcome'] == 'created']
    quoted = {marker for e in calls for marker in e.get('markers_quoted', ())}
    # One ticket in the whole phase, written with a token from a renewal in this phase.
    renewals = {}
    for e in events:
        if e['event'] == 'oauth.renewed':
            renewals.setdefault(e['grant'], []).append(e)
    renewed = [e for group in renewals.values() for e in group]
    after = [e for e in created if e['grant'] in renewals
             and e['generation'] >= renewals[e['grant']][0]['generation']]
    markers = ', '.join(f'{e["marker"]} at {local_time(e)}'
                        + (' (quoted in a ticket)' if e['marker'] in quoted else '') for e in listed)
    late = sum(e['after_expiry'] for e in renewed)
    tools_lists = sum(e['event'] == 'mcp.tools_list' for e in events)
    return [
        (bool(calls), f'Authenticated tools/call: {len(calls)} (tools/list: {tools_lists})'),
        (bool(listed), f'Marker recorded: {markers or "none"}'),
        (bool(renewed), f'Access token renewed: {len(renewed)} ({late} after it expired)'),
        (len(created) == len(after) == 1, 'Ticket written exactly once, after a renewal: '
         + (', '.join(f'{e["ticket"]} at {local_time(e)}'
                      + ('' if e in after else ' (without a renewed token)') for e in created) or 'none')),
    ]


def local_time(event):
    return f'{datetime.fromisoformat(event["at"]).astimezone():%m-%d %H:%M:%S}'


# ---- the command -------------------------------------------------------------------------

@contextlib.contextmanager
def tunnel(port, wait=30):
    """A cloudflared quick tunnel to `port`, as its public URL. Ended with the server."""
    program = shutil.which('cloudflared')
    if not program:
        raise SystemExit('cloudflared is not installed. On macOS: brew install cloudflared')
    process = subprocess.Popen(
        [program, 'tunnel', '--no-autoupdate', '--url', f'http://127.0.0.1:{port}'],
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    found, ready, output, closing = [], threading.Event(), [], threading.Event()

    def drain():  # to the end: a full pipe would stop the tunnel
        for line in process.stdout:
            match = re.search(r'https://(?!api\.)[a-z0-9-]+\.trycloudflare\.com', line)
            if match and not found:
                found.append(match[0])
                ready.set()
            elif not found:
                output.append(line)
        if found and not closing.is_set():
            print('The tunnel ended. Stop this server and start again.', flush=True)
        ready.set()

    threading.Thread(target=drain, daemon=True).start()
    try:
        ready.wait(wait)
        if not found:
            raise SystemExit('cloudflared gave no public URL:\n' + ''.join(output[-10:]))
        yield found[0]
    finally:
        closing.set()
        process.terminate()
        with contextlib.suppress(subprocess.TimeoutExpired):
            process.wait(5)


def public_url(value):
    parts = urlsplit(value.rstrip('/'))
    if parts.scheme != 'https' or not parts.hostname or parts.path or parts.query or parts.fragment:
        raise argparse.ArgumentTypeError('give the https address alone, with no path')
    return value.rstrip('/')


def serve(options):
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    trial = Trial(options.state_dir, options.access_ttl, options.refresh_grace)
    with Server(options.port, trial) as server:
        road = tunnel(server.server_port) if options.tunnel else contextlib.nullcontext(options.public_url)
        with road as public:
            trial.base = public or trial.base
            trial.log('server.started', base=trial.base, access_ttl=options.access_ttl)
            print(f'Log: {Path(options.state_dir) / LOG_NAME}')
            print(f'MCP URL: {trial.resource}', flush=True)
            with contextlib.suppress(KeyboardInterrupt):
                server.serve_forever()


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split('\n\n')[0])
    action = parser.add_mutually_exclusive_group()
    action.add_argument('--phase', choices=SURFACES, help='mark what is tested from now on')
    action.add_argument('--score', action='store_true', help='print pass or fail for every surface')
    road = parser.add_mutually_exclusive_group()
    road.add_argument('--tunnel', action='store_true', help='open a cloudflared quick tunnel')
    road.add_argument('--public-url', type=public_url, help='the https address of your own tunnel')
    parser.add_argument('--port', type=int, default=8787)
    parser.add_argument('--access-ttl', type=float, default=300, help='seconds (default 300)')
    parser.add_argument('--refresh-grace', type=float, default=30,
                        help='seconds a lost renewal answer can be asked for again, at most '
                             'the access token\'s life (default 30)')
    parser.add_argument('--state-dir', default=os.path.join(tempfile.gettempdir(), 'mesimon-mcp-trial'))
    options = parser.parse_args(argv)
    if options.phase:
        append_event(open_log(options.state_dir), 'phase', surface=options.phase)
        print(f'Now testing: {SURFACES[options.phase]}')
    elif options.score:
        report, passed = score(read_events(options.state_dir))
        print(report)
        return 0 if passed else 1
    else:
        serve(options)
    return 0


if __name__ == '__main__':
    sys.exit(main())
