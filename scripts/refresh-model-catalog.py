#!/usr/bin/env python3
"""Refresh Central's picker inventory without starting an inference turn."""

import argparse
import json
import os
from pathlib import Path
import queue
import re
import signal
import subprocess
import tempfile
import threading
import time


def app_server_models(binary, provider):
    muse = provider == 'muse'
    args = [binary, 'serve'] if muse else [binary, 'app-server', '--listen', 'stdio://']
    with tempfile.TemporaryDirectory(prefix='central-catalog-') as scratch:
        child = subprocess.Popen(
            args, cwd=scratch, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL, text=True, encoding='utf-8', start_new_session=os.name != 'nt',
        )
        responses = queue.Queue()
        deadline = time.monotonic() + 20

        def read_stdout():
            for line in child.stdout:
                try:
                    responses.put(json.loads(line))
                except ValueError:
                    continue
            responses.put(None)

        def send(message):
            if muse:
                message['jsonrpc'] = '2.0'
            child.stdin.write(json.dumps(message) + '\n')
            child.stdin.flush()

        def request(ident, method, params):
            send({'id': ident, 'method': method, 'params': params})
            while True:
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise TimeoutError('catalog timed out')
                response = responses.get(timeout=remaining)
                if response is None:
                    raise RuntimeError('provider closed its catalog connection')
                if isinstance(response, dict) and response.get('id') == ident:
                    if 'result' not in response:
                        raise RuntimeError('provider refused ' + method)
                    return response['result']

        threading.Thread(target=read_stdout, daemon=True).start()
        try:
            initialize = {'clientInfo': {'name': 'central', 'title': 'Central', 'version': '1'}}
            if not muse:
                initialize['capabilities'] = {'experimentalApi': True}
            request(1, 'initialize', initialize)
            send({'method': 'initialized', 'params': {}})
            if muse:
                result = request(2, 'model/list', {})
                return {entry['modelId'] for entry in result['models']}, {}
            models = {}
            cursor = None
            for ident in range(2, 22):
                result = request(ident, 'model/list', {
                    'limit': 100, 'cursor': cursor, 'includeHidden': True,
                })
                for entry in result['data']:
                    model = entry.get('model') or entry['id']
                    efforts = [
                        item['reasoningEffort'] for item in entry.get('supportedReasoningEfforts', [])
                        if item.get('reasoningEffort')
                    ]
                    models[model] = {'values': efforts, 'default': entry.get('defaultReasoningEffort')}
                next_cursor = result.get('nextCursor')
                if not next_cursor:
                    return set(models), models
                if next_cursor == cursor:
                    break
                cursor = next_cursor
            raise RuntimeError('catalog pagination did not finish')
        finally:
            if child.stdin and not child.stdin.closed:
                try:
                    child.stdin.close()
                except OSError:
                    pass
            try:
                child.wait(timeout=1)
            except subprocess.TimeoutExpired:
                if os.name == 'nt':
                    child.kill()
                else:
                    try:
                        os.killpg(child.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                child.wait(timeout=4)


def provider_models(provider, binary):
    if provider == 'opencode':
        result = subprocess.run(
            [binary, 'models', '--standalone'], capture_output=True, text=True,
            timeout=25, check=True,
        )
        return {
            line.strip() for line in result.stdout.splitlines()
            if re.fullmatch(r'[^\s/]+/[^\s]+', line.strip())
        }, {}
    if provider == 'agy':
        return agy_acp_models(binary)
    return app_server_models(binary, provider)


def agy_acp_models(binary):
    with tempfile.TemporaryDirectory(prefix='central-agy-catalog-') as scratch:
        child = subprocess.Popen(
            [binary, 'acp', '--disable-telemetry'],
            cwd=scratch,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
            encoding='utf-8',
            start_new_session=os.name != 'nt',
        )
        responses = queue.Queue()
        deadline = time.monotonic() + 25

        def read_stdout():
            for line in child.stdout:
                try:
                    responses.put(json.loads(line))
                except ValueError:
                    continue
            responses.put(None)

        def request(ident, method, params):
            child.stdin.write(json.dumps({
                'jsonrpc': '2.0',
                'id': ident,
                'method': method,
                'params': params,
            }) + '\n')
            child.stdin.flush()
            while True:
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise TimeoutError('agy catalog timed out')
                response = responses.get(timeout=remaining)
                if response is None:
                    raise RuntimeError('agy closed its ACP catalog connection')
                if isinstance(response, dict) and response.get('id') == ident:
                    if 'result' not in response:
                        raise RuntimeError('agy refused ' + method)
                    return response['result']

        threading.Thread(target=read_stdout, daemon=True).start()
        try:
            request(1, 'initialize', {
                'protocolVersion': 1,
                'clientCapabilities': {},
                'clientInfo': {'name': 'central', 'title': 'Central', 'version': '1'},
            })
            opened = request(2, 'session/new', {'cwd': scratch, 'mcpServers': []})
            session_id = opened['sessionId']
            config_options = opened.get('configOptions') or []
            model_opt = next(
                (opt for opt in config_options if opt.get('category') == 'model' and opt.get('type') == 'select'),
                None,
            )
            if not model_opt:
                raise RuntimeError('agy did not advertise model configOptions')
            models = [opt['value'] for opt in (model_opt.get('options') or []) if opt.get('value')]
            efforts = {}
            for idx, model_id in enumerate(models, start=3):
                updated = request(idx, 'session/set_config_option', {
                    'sessionId': session_id,
                    'configId': model_opt['id'],
                    'value': model_id,
                })
                opts = updated.get('configOptions') or []
                thought_opt = next(
                    (opt for opt in opts if opt.get('category') == 'thought_level' and opt.get('type') == 'select'),
                    None,
                )
                if thought_opt:
                    efforts[model_id] = {
                        'values': [opt['value'] for opt in (thought_opt.get('options') or []) if opt.get('value')],
                        'default': thought_opt.get('currentValue'),
                    }
                else:
                    efforts[model_id] = {'values': [], 'default': None}
            return set(models), efforts
        finally:
            if child.stdin and not child.stdin.closed:
                try:
                    child.stdin.close()
                except OSError:
                    pass
            try:
                child.wait(timeout=1)
            except subprocess.TimeoutExpired:
                if os.name == 'nt':
                    child.kill()
                else:
                    try:
                        os.killpg(child.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                child.wait(timeout=4)


def load_json(path):
    return json.loads(path.read_text(encoding='utf-8')) if path.exists() else {}


def write_json(path, data):
    with tempfile.NamedTemporaryFile(mode='w', encoding='utf-8', dir=path.parent,
                                     delete=False) as temporary:
        json.dump(data, temporary, indent=2, ensure_ascii=False)
        temporary.write('\n')
    try:
        os.replace(temporary.name, path)
    finally:
        Path(temporary.name).unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--state-dir', type=Path,
                        default=Path(os.environ.get('CENTRAL_STATE_DIR', '.central')))
    args = parser.parse_args()
    args.state_dir.mkdir(parents=True, exist_ok=True)
    path = args.state_dir / 'model-catalog.json'
    catalogs = load_json(path)
    succeeded = False
    for provider in ('codex', 'muse', 'opencode', 'agy'):
        try:
            config = load_json(args.state_dir / (provider + '.json'))
            binary = config.get('binary', provider)
            models, efforts = provider_models(provider, binary)
            if provider == 'codex':
                write_json(args.state_dir / 'codex-model-efforts.json', efforts)
            elif provider == 'agy':
                write_json(args.state_dir / 'agy-model-efforts.json', efforts)
            catalogs[provider] = sorted(models)
            print(f'{provider}: {len(models)} models')
            succeeded = True
        except (OSError, TimeoutError, ValueError, KeyError, TypeError, RuntimeError,
                queue.Empty, subprocess.SubprocessError):
            print(f'{provider}: catalog unavailable; kept previous entries')
    if not succeeded:
        return 1
    write_json(path, catalogs)
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
