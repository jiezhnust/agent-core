import json
import unittest
from unittest.mock import patch
from phone_executor import PhoneExecutor, compact_layout, validate


class FakeDriver:
    def __init__(self):
        self.text = 'home'
        self.actions = []
        self.closed = False
        self.fail_layout = False

    def start_app(self, bundle, ability):
        self.actions.append(('launch', bundle))
        self.text = 'settings'

    def click(self, target):
        self.actions.append(('click', target))
        self.text = 'changed'

    def press_back(self):
        self.actions.append(('back',))
        self.text = 'home'

    def swipe(self, direction):
        self.actions.append(('swipe', direction))
        self.text = 'scrolled'

    def shell(self, command):
        if self.fail_layout:
            raise ConnectionError('transport lost')
        return json.dumps({'attributes': {'text': self.text}}) if command.startswith('cat ') else ''

    def close(self):
        self.closed = True


def request(action, args=None):
    return {'device': 'phone', 'action': action, 'args': args or {}}


class ExecutorTests(unittest.TestCase):
    def test_return_to_agent_launches_fixed_app_and_requires_foreground_verification(self):
        driver = FakeDriver()
        executor = PhoneExecutor(lambda: driver)
        with patch('phone_executor.verify_agent_foreground') as verify:
            result = executor.execute(request('phone_return_to_agent'))
            self.assertTrue(result['result']['returned_to_agent'])
            self.assertEqual(driver.actions, [('launch', 'com.zj67.myapplication')])
            verify.assert_called_once_with(driver)
        with patch('phone_executor.verify_agent_foreground', side_effect=RuntimeError('not focused')):
            result = executor.execute(request('phone_return_to_agent'))
            self.assertFalse(result['ok'])
            self.assertTrue(result['action_completed'])

    def test_reuses_driver_and_returns_post_action_layout_for_every_action(self):
        created = []
        def factory():
            created.append(FakeDriver())
            return created[-1]
        executor = PhoneExecutor(factory, selector=lambda text: text)
        self.assertFalse(executor.execute(request('phone_read_layout'))['connection_reused'])
        for action, args, expected in [
            ('phone_launch_app', {'bundle': 'settings', 'ability': 'Main'}, 'settings'),
            ('phone_click_text', {'text': 'dark'}, 'changed'),
            ('phone_tap', {'x': 10, 'y': 20}, 'changed'),
            ('phone_swipe', {'direction': 'up'}, 'scrolled'),
            ('phone_back', {}, 'home'),
        ]:
            result = executor.execute(request(action, args))
            self.assertTrue(result['ok'])
            self.assertTrue(result['connection_reused'])
            self.assertEqual(result['result']['layout']['nodes'][0]['text'], expected)
        self.assertEqual(len(created), 1)
        self.assertFalse(created[0].closed)
        executor.close()
        self.assertTrue(created[0].closed)

    def test_post_action_failure_is_not_replayed_and_next_read_reconnects(self):
        drivers = [FakeDriver(), FakeDriver()]
        executor = PhoneExecutor(lambda: drivers.pop(0), selector=lambda text: text)
        executor.execute(request('phone_read_layout'))
        first = executor.driver
        first.fail_layout = True
        failed = executor.execute(request('phone_click_text', {'text': 'dark'}))
        self.assertFalse(failed['ok'])
        self.assertTrue(failed['action_completed'])
        self.assertTrue(failed['state_uncertain'])
        self.assertEqual(first.actions, [('click', 'dark')])
        self.assertTrue(first.closed)
        self.assertTrue(executor.execute(request('phone_read_layout'))['ok'])
        self.assertEqual(executor.driver.actions, [])

    def test_rejects_wrong_device_unknown_action_and_command_injection(self):
        for request in [
            {'device': 'other', 'action': 'phone_back', 'args': {}},
            {'device': 'phone', 'action': 'shell', 'args': {}},
            {'device': 'phone', 'action': 'phone_launch_app', 'args': {'bundle': 'x; reboot', 'ability': 'Main'}},
            {'device': 'phone', 'action': 'phone_tap', 'args': {'x': True, 'y': 1}},
        ]:
            with self.assertRaises(ValueError):
                validate(request)

    def test_layout_preserves_state_and_bounds_and_limits_output(self):
        node = {'attributes': {'text': '深色模式', 'checked': 'true', 'bounds': '[0,0][100,100]'}}
        result = compact_layout({'children': [node] * 200})
        self.assertEqual(len(result['nodes']), 160)
        self.assertEqual(result['nodes'][0]['checked'], 'true')
        self.assertTrue(result['truncated'])


if __name__ == '__main__':
    unittest.main()
