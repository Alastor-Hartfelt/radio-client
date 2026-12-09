// Android-emulated Chromium input driver for the synthetic same-socket fixture.
import assert from 'node:assert/strict';
import { devices } from 'playwright';

const pixel = devices['Pixel 7 landscape'];
export const touchDevice = {
  ...pixel, viewport: { ...pixel.viewport, height: 530 }, screen: { ...pixel.screen, height: 530 },
};

export async function createTouchTransitionInput(page) {
  const cdp = await page.context().newCDPSession(page);
  const panel = page.locator('#fixture-touch-controls');
  const forward = panel.getByRole('button', { name: 'Hold to move forward' });
  const waitActive = value => page.waitForFunction(
    value => document.querySelector('#game').dataset.touchActive === value,
    String(value), { polling: 20, timeout: 3500 },
  );
  let contact;

  return {
    probeName: 'probe_eagler_local_touch',

    async screenshot(canvas) {
      // Full-element/captureBeyondViewport screenshots reset Chromium's touch
      // emulation. Capture only the visible canvas to preserve the real contact.
      const clip = await canvas.evaluate(element => {
        const rect = element.getBoundingClientRect();
        const dpad = document.querySelector('.fixture-dpad').getBoundingClientRect();
        const jump = document.querySelector('#fixture-touch-jump').getBoundingClientRect();
        const x = Math.max(0, Math.ceil(rect.left), Math.ceil(dpad.right));
        const y = Math.max(0, Math.ceil(rect.top));
        return {
          x, y, scale: 1,
          width: Math.floor(Math.min(rect.right, visualViewport.width, jump.left)) - x,
          height: Math.floor(Math.min(rect.bottom, visualViewport.height)) - y,
        };
      });
      assert.ok(clip.width > 0 && clip.height > 0, 'visible canvas screenshot');
      const { data } = await cdp.send('Page.captureScreenshot', {
        format: 'png', captureBeyondViewport: false, clip,
      });
      return Buffer.from(data, 'base64');
    },

    async hold() {
      assert.equal(contact, undefined, 'release the previous finger first');
      assert.equal(await panel.count(), 1);
      assert.equal(await panel.getAttribute('data-state'), 'enabled');
      assert.equal(await page.evaluate(() =>
        navigator.maxTouchPoints > 0 && /Android/.test(navigator.userAgent)), true);
      const box = await forward.boundingBox();
      assert.ok(box && box.width >= 40 && box.height >= 40, 'usable touch target');
      await forward.evaluate(button => {
        globalThis.transitionTouch = { button, down: null, move: null };
        button.addEventListener('pointerdown', event => {
          transitionTouch.down = [event.isTrusted, event.pointerType, event.pointerId];
        }, { capture: true, once: true });
      });
      contact = { x: box.x + box.width / 2, y: box.y + box.height / 2, id: 1 };
      await cdp.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [contact] });
      const down = await page.evaluate(() => transitionTouch.down);
      assert.deepEqual(down?.slice(0, 2), [true, 'touch'], 'only trusted touch may drive the fixture');
      await waitActive(true);
      assert.equal(await forward.getAttribute('aria-pressed'), 'true');
    },

    async assertResetWithHeldFinger() {
      assert.ok(contact, 'the physical finger must remain down after reset');
      await waitActive(false);
      assert.equal(await forward.getAttribute('aria-pressed'), 'false');
      assert.equal(await forward.evaluate(button => button === transitionTouch.button), true);
      await page.evaluate(() => {
        document.addEventListener('pointermove', event => {
          transitionTouch.move = [event.isTrusted, event.pointerType, event.pointerId];
        }, { capture: true, once: true });
      });
      contact = { ...contact, x: contact.x + 4 };
      await cdp.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [contact] });
      await page.waitForFunction(() => transitionTouch.move !== null, null, { timeout: 2500 });
      assert.deepEqual(await page.evaluate(() => transitionTouch.move), await page.evaluate(() => transitionTouch.down),
        'same trusted physical finger was still present when it moved');
      await waitActive(false);
      assert.equal(await forward.getAttribute('aria-pressed'), 'false');
    },

    async release() {
      assert.ok(contact);
      await cdp.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
      contact = undefined;
      await waitActive(false);
    },

    async assertEnded() {
      assert.equal(await panel.count(), 0);
    },
  };
}
