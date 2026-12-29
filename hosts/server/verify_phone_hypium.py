"""Harmless live-device smoke test; run on the cloud after unplugging USB.

Requires Hypium and an HDC connection to the direct tunnel's loopback port.
HDC commands must all use the same HDC server, including CLI fport commands.
"""
import argparse
import json

from hypium import BY, UiDriver


def mark(step, **values):
    print(json.dumps({'step': step, **values}, ensure_ascii=False), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--target', default='127.0.0.1:18889')
    parser.add_argument('--server-port', type=int, default=8710)
    args = parser.parse_args()
    driver = UiDriver.connect(device_sn=args.target,
                              connector_server=('127.0.0.1', args.server_port))
    try:
        mark('hypium_connected', model=driver.shell('param get const.product.model').strip())
        driver.start_app('com.huawei.hmos.settings', 'com.huawei.hmos.settings.MainAbility')
        driver.check_component_exist(BY.text('WLAN'), wait_time=5)
        mark('settings_verified', text='WLAN')
        driver.click(BY.text('WLAN'))
        driver.check_component_exist(BY.text('可用 WLAN'), wait_time=5)
        mark('navigation_verified', text='可用 WLAN')
        driver.press_back()
        driver.check_component_exist(BY.text('WLAN'), wait_time=5)
        mark('back_verified')
        driver.start_app('com.zj67.myapplication', 'EntryAbility')
        mark('complete', result='PASS')
    finally:
        driver.close()


if __name__ == '__main__':
    main()
