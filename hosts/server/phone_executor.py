"""Loopback-only dedicated phone tools. No arbitrary shell endpoint."""
import contextlib
import http.server
import json
import multiprocessing
import os
import re
import subprocess
import time


def validate(request):
    if request.get('device') != 'phone':
        raise ValueError('Unknown bound phone')
    action, args = request.get('action'), request.get('args')
    if not isinstance(args, dict):
        raise ValueError('Expected args object')
    if action == 'phone_launch_app':
        for field in ('bundle', 'ability'):
            if not isinstance(args.get(field), str) or not re.fullmatch(r'[A-Za-z0-9_.]{1,160}', args[field]):
                raise ValueError('Invalid app identifier')
    elif action == 'phone_click_text':
        if not isinstance(args.get('text'), str) or not 1 <= len(args['text']) <= 200:
            raise ValueError('Invalid target text')
    elif action == 'phone_tap':
        for field in ('x', 'y'):
            if type(args.get(field)) is not int or not 0 <= args[field] <= 10000:
                raise ValueError('Invalid coordinate')
    elif action == 'phone_swipe':
        if args.get('direction') not in ('up', 'down', 'left', 'right'):
            raise ValueError('Invalid direction')
    elif action not in ('phone_read_layout', 'phone_back', 'phone_return_to_agent'):
        raise ValueError('Unknown phone action')
    return action, args


def compact_layout(tree):
    nodes, pending = [], [tree]
    while pending and len(nodes) < 160:
        node = pending.pop()
        if isinstance(node, list):
            pending.extend(reversed(node))
        elif isinstance(node, dict):
            attrs = node.get('attributes', {})
            if attrs and (attrs.get('text') or str(attrs.get('clickable')).lower() == 'true' or str(attrs.get('checkable')).lower() == 'true'):
                nodes.append({key: str(attrs[key])[:200] for key in
                              ('text', 'id', 'type', 'bounds', 'checked', 'checkable', 'clickable') if key in attrs})
            pending.extend(reversed(node.get('children', [])))
            if 'attributes' not in node:
                pending.extend(v for v in node.values() if isinstance(v, (dict, list)))
    return {'nodes': nodes, 'truncated': bool(pending)}


def connect_driver():
    from hypium import UiDriver
    # A dropped/reopened phone tunnel needs a fresh HDC transport. Do this only
    # when constructing a driver, not before every operation on a warm session.
    targets = subprocess.run(['hdc', '-s', '18711', 'list', 'targets'],
                             capture_output=True, text=True, timeout=8).stdout
    if '127.0.0.1:18889' not in targets or 'Unauthorized' in targets:
        subprocess.run(['hdc', '-s', '18711', 'tconn', '127.0.0.1:18889'],
                       capture_output=True, timeout=10, check=True)
    return UiDriver.connect(device_sn='127.0.0.1:18889', connector_server=('127.0.0.1', 18711))


def text_selector(text):
    from hypium import BY
    return BY.text(text)


def verify_agent_foreground(driver):
    from hypium.model import WindowFilter
    if driver.check_window(WindowFilter().focused(True), bundle_name='com.zj67.myapplication') is False:
        raise RuntimeError('Agent app is not the focused window')


class PhoneExecutor:
    """Own one reusable driver. Failed actions are never automatically replayed."""
    def __init__(self, factory=connect_driver, selector=text_selector):
        self.factory, self.selector = factory, selector
        self.driver = None

    def close(self):
        driver, self.driver = self.driver, None
        if driver is not None:
            with contextlib.suppress(Exception):
                driver.close()

    def layout(self):
        path = '/data/local/tmp/agent-cloud-layout.json'
        self.driver.shell(f'uitest dumpLayout -p {path}')
        return compact_layout(json.loads(self.driver.shell(f'cat {path}')))

    def execute(self, request):
        action, args = validate(request)
        started = time.monotonic()
        reused = self.driver is not None
        executed = False
        try:
            if self.driver is None:
                self.driver = self.factory()
            if action == 'phone_launch_app':
                self.driver.start_app(args['bundle'], args['ability'])
            elif action == 'phone_click_text':
                self.driver.click(self.selector(args['text']))
            elif action == 'phone_tap':
                self.driver.click((args['x'], args['y']))
            elif action == 'phone_swipe':
                self.driver.swipe(args['direction'])
            elif action == 'phone_back':
                self.driver.press_back()
            elif action == 'phone_return_to_agent':
                self.driver.start_app('com.zj67.myapplication', 'EntryAbility')
            executed = action != 'phone_read_layout'
            if action == 'phone_return_to_agent':
                verify_agent_foreground(self.driver)
            layout = self.layout()
            data = layout if not executed else {'action': action, 'executed': True, 'layout': layout}
            if action == 'phone_return_to_agent':
                data['returned_to_agent'] = True
            return {'ok': True, 'result': data, 'connection_reused': reused,
                    'elapsed_ms': round((time.monotonic() - started) * 1000)}
        except Exception as error:
            # Drop a potentially broken connection. Reconnect on the NEXT call only.
            self.close()
            return {'ok': False, 'error': str(error)[:300],
                    'action_completed': executed, 'state_uncertain': action != 'phone_read_layout',
                    'note': 'Read the current layout before retrying any action; actions are never replayed automatically.'}


def worker_main(pipe):
    # Hypium emits logs from background threads too; discard them without growing
    # an in-memory StringIO for the lifetime of this persistent worker.
    with open(os.devnull, 'w') as sink, contextlib.redirect_stdout(sink), contextlib.redirect_stderr(sink):
        executor = PhoneExecutor()
        try:
            while True:
                request = pipe.recv()
                if request is None:
                    break
                pipe.send(executor.execute(request))
        except (EOFError, BrokenPipeError):
            pass
        finally:
            executor.close()
            pipe.close()


class PersistentWorker:
    """Keep the child and Hypium driver warm, retaining a hard per-call timeout."""
    def __init__(self, timeout=45):
        self.timeout = timeout
        self.process = None
        self.pipe = None

    def close(self):
        if self.process is not None:
            self.process.terminate()
            self.process.join(1)
            if self.process.is_alive():
                self.process.kill()
                self.process.join(1)
            self.process.close()
            self.process = None
        if self.pipe is not None:
            self.pipe.close()
            self.pipe = None

    def execute(self, request):
        validate(request)
        if self.process is None or not self.process.is_alive():
            self.close()
            context = multiprocessing.get_context('spawn')
            self.pipe, child = context.Pipe()
            self.process = context.Process(target=worker_main, args=(child,), daemon=True)
            self.process.start()
            child.close()
        try:
            self.pipe.send(request)
            if not self.pipe.poll(self.timeout):
                raise TimeoutError('Phone action exceeded 45 seconds')
            return self.pipe.recv()
        except (TimeoutError, EOFError, BrokenPipeError, OSError) as error:
            self.close()
            return {'ok': False, 'error': str(error)[:300], 'state_uncertain': True,
                    'note': 'Worker reset. Read layout before retrying; the action may have executed.'}


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        try:
            if self.path != '/action' or self.headers.get('Transfer-Encoding'):
                raise ValueError('Invalid request')
            length = int(self.headers.get('Content-Length', '0'))
            if not 0 < length <= 4096:
                raise ValueError('Invalid request size')
            self.connection.settimeout(5)
            raw = self.rfile.read(length)
            request = json.loads(raw)
            validate(request)
            result = self.server.worker.execute(request)
        except Exception as error:
            result = {'ok': False, 'error': str(error)[:300]}
        body = json.dumps(result, ensure_ascii=False).encode()
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body)))
        self.send_header('Connection', 'close')
        self.end_headers()
        self.wfile.write(body)


if __name__ == '__main__':
    server = http.server.HTTPServer(('127.0.0.1', 18084), Handler)
    server.worker = PersistentWorker()
    try:
        server.serve_forever()
    finally:
        server.worker.close()
        server.server_close()
