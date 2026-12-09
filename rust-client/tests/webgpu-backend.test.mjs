import assert from 'node:assert/strict';
import test from 'node:test';
import { makeWebGpuRenderer, MAX_PREVIEW_MESH_BYTES } from '../webgpu.js';

const TRIANGLE = 27;
const bufferSize = 1024 * 1024;
const uniforms = () => new Float32Array(20);
const mesh = (triangles, fill = 0.25) => new Float32Array(TRIANGLE * triangles).fill(fill);
const deferred = () => {
  let resolve;
  const promise = new Promise(accept => { resolve = accept; });
  return { promise, resolve };
};

function fixture(t, options = {}) {
  const log = {
    buffers: [], depths: [], writes: [], passes: [], configured: 0, unconfigured: 0,
    destroyedDevice: 0, scopes: [], submitted: 0, claimed: 0, depthViews: [],
  };
  const lost = deferred();
  function resource(description) {
    return {
      ...description, destroyed: 0,
      destroy() {
        this.destroyed++;
        if (options.destroyError?.(description)) throw new Error('simulated resource destroy failure');
      },
    };
  }
  const device = Object.assign(new EventTarget(), {
    lost: lost.promise,
    limits: { maxBufferSize: options.maxBufferSize ?? bufferSize, maxTextureDimension2D: options.maxTextureDimension2D ?? 2048 },
    queue: {
      writeBuffer(buffer, offset, array) {
        assert.equal(buffer.destroyed, 0);
        assert.ok(Number.isInteger(offset) && offset >= 0 && offset % 4 === 0);
        assert.ok(offset + array.byteLength <= buffer.size);
        if (options.writeError?.(buffer)) throw new Error('simulated write failure');
        log.writes.push({ buffer, offset, floats: array.length, values: array.slice() });
      },
      submit(commands) {
        assert.equal(commands.length, 1);
        if (options.submitError?.()) throw new Error('simulated frame submit failure');
        log.submitted++;
      },
      onSubmittedWorkDone: () => options.finished ?? Promise.resolve(),
    },
    pushErrorScope(scope) { log.scopes.push(scope); },
    async popErrorScope() {
      assert.equal(log.scopes.pop(), 'validation');
      return options.validationError ? { message: options.validationError } : null;
    },
    createShaderModule: options.createShaderModule ?? (info => info),
    async createRenderPipelineAsync(info) {
      assert.equal(info.vertex.buffers[0].arrayStride, 36);
      assert.equal(info.depthStencil.format, 'depth24plus');
      return options.pipelineGate ?? { getBindGroupLayout: () => ({}), ...info };
    },
    createBuffer(description) {
      assert.ok(description.size > 0);
      const buffer = resource(description);
      log.buffers.push(buffer);
      return buffer;
    },
    createBindGroup: info => info,
    createTexture(description) {
      const depth = resource(description);
      depth.createView = () => {
        if (options.viewError?.()) throw new Error('simulated depth view failure');
        const view = { depth };
        log.depthViews.push(view);
        return view;
      };
      log.depths.push(depth);
      return depth;
    },
    createCommandEncoder() {
      return {
        beginRenderPass(options) {
          const pass = { options, count: null, bound: null };
          log.passes.push(pass);
          return {
            setPipeline() {},
            setBindGroup() {},
            setVertexBuffer(_, buffer) { pass.bound = buffer; },
            draw(count) { pass.count = count; },
            end() {},
          };
        },
        finish: () => ({}),
      };
    },
    destroy() { log.destroyedDevice++; lost.resolve({ reason: 'destroyed' }); },
  });
  const canvas = {
    width: 300,
    height: 150,
    getContext(name) {
      assert.equal(name, 'webgpu');
      log.claimed++;
      return {
        configure() {
          if (options.configureError) throw new Error('simulated configure failure');
          log.configured++;
        },
        unconfigure() {
          log.unconfigured++;
          if (options.unconfigureError) throw new Error('simulated unconfigure failure');
        },
        getCurrentTexture() { return { createView: () => ({}) }; },
      };
    },
  };
  const gpu = {
    requestAdapter: options.noAdapter
      ? async () => null
      : async () => ({ requestDevice: () => options.deviceGate ?? Promise.resolve(device) }),
    getPreferredCanvasFormat: () => 'bgra8unorm',
  };
  for (const [name, value] of [
    ['navigator', { gpu: options.noGpu ? undefined : gpu }],
    ['GPUBufferUsage', { VERTEX: 1, COPY_DST: 2, UNIFORM: 4 }],
    ['GPUTextureUsage', { RENDER_ATTACHMENT: 1 }],
  ]) {
    const original = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, value });
    t.after(() => {
      if (original) Object.defineProperty(globalThis, name, original);
      else delete globalThis[name];
    });
  }
  return { canvas, device, lost, log };
}

test('entry remains compatible with the nonempty generated demo and detached callbacks', async t => {
  const { canvas, log } = fixture(t);
  const renderer = await makeWebGpuRenderer(canvas, () => mesh(1));
  const { draw, dispose } = renderer;
  assert.equal(renderer.count, 3);
  assert.equal(log.configured, 1);
  assert.equal(log.passes[0].count, 3);
  assert.equal(log.submitted, 1);
  assert.equal(log.scopes.length, 0);
  draw(uniforms(), 300, 150);
  assert.equal(log.depths.length, 1, 'unchanged viewport reuses its depth buffer');
  assert.equal(log.depthViews.length, 1, 'unchanged viewport reuses its GPUTextureView too');
  draw(uniforms(), 640, 480);
  assert.deepEqual([canvas.width, canvas.height], [640, 480]);
  assert.deepEqual(log.depths[1].size, [640, 480]);
  assert.equal(log.depths[0].destroyed, 1);
  assert.throws(() => draw(uniforms(), 2049, 480), /viewport/);
  assert.throws(() => draw(uniforms(), 640, 1537), /viewport/);
  assert.throws(() => draw(new Float32Array(19), 640, 480), /uniforms/);
  dispose();
  dispose();
  assert.equal(log.destroyedDevice, 1);
  assert.equal(log.unconfigured, 1);
  assert.equal(log.depths[1].destroyed, 1);
  assert.ok(log.buffers.every(buffer => buffer.destroyed === 1));
  assert.throws(() => draw(uniforms(), 640, 480), /disposed/);
});

test('empty startup and dynamic empty/reused/reallocated uploads never bind stale geometry', async t => {
  const { canvas, log } = fixture(t);
  const renderer = await makeWebGpuRenderer(canvas, () => mesh(0));
  const { draw, replaceMesh } = renderer;
  assert.equal(renderer.count, 0);
  assert.equal(log.buffers.length, 1, 'empty startup allocates uniform only');
  assert.equal(log.passes[0].count, null);
  assert.equal(log.passes[0].options.colorAttachments[0].loadOp, 'clear');
  assert.equal(log.depths.length, 0);
  assert.equal(log.writes.length, 0);
  draw(uniforms(), 400, 250);
  assert.equal(log.passes.at(-1).options.depthStencilAttachment, undefined);
  assert.equal(log.depths.length, 0, 'empty resizes never allocate depth');

  assert.equal(replaceMesh(mesh(1)), 3);
  const first = log.buffers.at(-1);
  draw(uniforms(), 300, 150);
  assert.equal(log.passes.at(-1).bound, first);
  assert.equal(log.passes.at(-1).count, 3);

  assert.equal(replaceMesh(mesh(4)), 12);
  const grown = log.buffers.at(-1);
  assert.notEqual(grown, first);
  assert.equal(first.destroyed, 1);
  assert.equal(replaceMesh(mesh(1)), 3);
  assert.equal(log.buffers.at(-1), grown, 'smaller meshes reuse capacity');
  const writes = log.writes.length;
  assert.equal(replaceMesh(mesh(0)), 0);
  assert.equal(log.writes.length, writes);
  draw(uniforms(), 300, 150);
  assert.equal(log.passes.at(-1).count, null);
  assert.equal(log.passes.at(-1).bound, null);
  assert.equal(log.passes.at(-1).options.depthStencilAttachment, undefined);
  assert.equal(log.depths[0].destroyed, 1, 'clearing an emptied mesh releases old depth');
  assert.equal(log.writes.length, writes, 'clear-only frames do not write camera uniforms');
  assert.equal(replaceMesh(mesh(1)), 3);
  assert.equal(log.buffers.at(-1), grown);
  renderer.dispose();
});

test('malformed, non-finite, oversized or failed replacement leaves the previous draw count safe', async t => {
  let throwWrite = false;
  const { canvas, log } = fixture(t, {
    maxBufferSize: 500,
    writeError: buffer => throwWrite && buffer.label.includes('vertices'),
  });
  const renderer = await makeWebGpuRenderer(canvas, () => mesh(1));
  const prior = log.buffers.at(-1);
  const count = log.buffers.length;
  assert.throws(() => renderer.replaceMesh([1, 2, 3]), /Float32Array/);
  assert.throws(() => renderer.replaceMesh(new Float32Array(18)), /complete triangles/);
  assert.throws(() => renderer.replaceMesh(mesh(1, NaN)), /non-finite/);
  assert.throws(() => renderer.replaceMesh(mesh(5)), /upload budget/);
  assert.equal(log.buffers.length, count);
  // The three-triangle mesh grows capacity. A synchronous failed write must
  // destroy only the new buffer and retain the old mesh.
  throwWrite = true;
  assert.throws(() => renderer.replaceMesh(mesh(3)), /simulated write failure/);
  assert.equal(log.buffers.at(-1).destroyed, 1);
  assert.equal(prior.destroyed, 0);
  assert.equal(renderer.count, 3);
  renderer.draw(uniforms(), 300, 150);
  assert.equal(log.passes.at(-1).bound, prior);
  assert.equal(log.passes.at(-1).count, 3);
  renderer.dispose();
});

test('server-wide upload cap applies independently of the adapter limit', async t => {
  const { canvas, log } = fixture(t, { maxBufferSize: MAX_PREVIEW_MESH_BYTES * 2 });
  const renderer = await makeWebGpuRenderer(canvas, () => mesh(0));
  assert.throws(() => renderer.replaceMesh(new Float32Array(MAX_PREVIEW_MESH_BYTES / 4 + TRIANGLE)), /upload budget/);
  assert.equal(log.buffers.length, 1);
  renderer.dispose();
});

test('adapter missing and canvas configuration failure reject for caller fallback', async t => {
  await t.test('WebGPU absent', async child => {
    const { canvas, log } = fixture(child, { noGpu: true });
    await assert.rejects(makeWebGpuRenderer(canvas, () => mesh(0)), /WebGPU is unavailable/);
    assert.equal(log.claimed, 0);
  });
  await t.test('adapter missing', async child => {
    const { canvas, log } = fixture(child, { noAdapter: true });
    await assert.rejects(makeWebGpuRenderer(canvas, () => mesh(0)), /No WebGPU adapter/);
    assert.equal(log.claimed, 0);
  });
  await t.test('GPU validation captured before backend is ready', async child => {
    const { canvas, log } = fixture(child, { validationError: 'validation rejected' });
    await assert.rejects(makeWebGpuRenderer(canvas, () => mesh(1)), /WebGPU startup validation: validation rejected/);
    assert.equal(log.destroyedDevice, 1);
  });
  await t.test('configuration failed after claiming canvas', async child => {
    const { canvas, log } = fixture(child, { configureError: true });
    await assert.rejects(makeWebGpuRenderer(canvas, () => mesh(1)), /simulated configure failure/);
    assert.equal(log.claimed, 1);
    assert.equal(log.unconfigured, 1);
    assert.equal(log.destroyedDevice, 1);
    assert.equal(log.scopes.length, 0);
  });
});

test('startup device loss and stalled queue reject rather than reporting a ready renderer', async t => {
  await t.test('device lost before queue completion', async child => {
    const { canvas, lost, log } = fixture(child, { finished: deferred().promise });
    const notices = [];
    const pending = makeWebGpuRenderer(canvas, () => mesh(1), reason => notices.push(reason));
    const assertion = assert.rejects(pending, /startup GPU lost/);
    await new Promise(resolve => setImmediate(resolve));
    lost.resolve({ message: 'startup GPU lost' });
    await assertion;
    assert.deepEqual(notices, []);
    assert.equal(log.destroyedDevice, 1);
  });
  await t.test('late pipeline after loss cannot reclaim resources or canvas', async child => {
    const gate = deferred();
    const { canvas, lost, log } = fixture(child, { pipelineGate: gate.promise });
    const pending = makeWebGpuRenderer(canvas, () => mesh(1));
    const assertion = assert.rejects(pending, /device lost during pipeline/);
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(log.scopes.length, 1);
    lost.resolve({ message: 'device lost during pipeline' });
    await assertion;
    gate.resolve({ getBindGroupLayout: () => ({}) });
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(log.scopes.length, 0);
    assert.equal(log.claimed, 0);
    assert.equal(log.buffers.length, 0);
    assert.equal(log.destroyedDevice, 1);
  });
  await t.test('late device after timeout is destroyed without claiming the canvas', async child => {
    const gate = deferred();
    const { canvas, device, log } = fixture(child, { deviceGate: gate.promise });
    await assert.rejects(
      makeWebGpuRenderer(canvas, () => mesh(1), undefined, { startupTimeoutMs: 15 }),
      /startup did not finish/,
    );
    gate.resolve(device);
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(log.claimed, 0);
    assert.equal(log.destroyedDevice, 1);
  });
  await t.test('queue never completes', async child => {
    const { canvas, log } = fixture(child, { finished: deferred().promise });
    await assert.rejects(
      makeWebGpuRenderer(canvas, () => mesh(1), undefined, { startupTimeoutMs: 15 }),
      /startup did not finish/,
    );
    assert.equal(log.submitted, 1);
    assert.equal(log.destroyedDevice, 1);
  });
});

test('running device loss reports once, cleans up, and prevents future draws or uploads', async t => {
  const { canvas, device, lost, log } = fixture(t);
  const notices = [];
  const renderer = await makeWebGpuRenderer(canvas, () => mesh(1), reason => notices.push(reason));
  lost.resolve({ message: 'runtime GPU lost' });
  await new Promise(resolve => setImmediate(resolve));
  device.dispatchEvent(Object.assign(new Event('uncapturederror'), { error: { message: 'later' } }));
  assert.deepEqual(notices, ['runtime GPU lost']);
  assert.equal(log.destroyedDevice, 1);
  assert.throws(() => renderer.draw(uniforms(), 300, 150), /runtime GPU lost/);
  assert.throws(() => renderer.replaceMesh(mesh(0)), /runtime GPU lost/);
  renderer.dispose();
  assert.equal(log.destroyedDevice, 1);
});



test('failed resize views and submissions retire only the tentative target', async t => {
  let failure = '';
  const { canvas, log } = fixture(t, {
    viewError: () => failure === 'view',
    submitError: () => failure === 'submit',
  });
  const renderer = await makeWebGpuRenderer(canvas, () => mesh(1));
  const first = log.depths[0];
  const firstView = log.depthViews[0];
  failure = 'view';
  assert.throws(() => renderer.draw(uniforms(), 640, 480), /depth view failure/);
  assert.equal(log.depths[1].destroyed, 1);
  assert.equal(first.destroyed, 0);

  failure = 'submit';
  assert.throws(() => renderer.draw(uniforms(), 640, 480), /frame submit failure/);
  assert.equal(log.depths[2].destroyed, 1);
  assert.equal(first.destroyed, 0);

  failure = '';
  renderer.draw(uniforms(), 300, 150);
  assert.equal(log.passes.at(-1).options.depthStencilAttachment.view, firstView);
  assert.equal(log.depths.length, 3);

  renderer.draw(uniforms(), 640, 480);
  assert.equal(log.depths.length, 4);
  assert.equal(first.destroyed, 1);
  assert.equal(log.depths[3].destroyed, 0);
  renderer.dispose();
  assert.ok(log.depths.every(target => target.destroyed === 1));
});

test('runtime validation error cleans every resource even if teardown throws', async t => {
  const { canvas, device, log } = fixture(t, {
    unconfigureError: true,
    destroyError: description => description.label.includes('depth'),
  });
  const notices = [];
  const renderer = await makeWebGpuRenderer(canvas, () => mesh(1), reason => notices.push(reason));
  const event = Object.assign(new Event('uncapturederror', { cancelable: true }), {
    error: { message: 'render validation failed' },
  });
  assert.equal(device.dispatchEvent(event), false);
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(notices, ['render validation failed']);
  assert.equal(log.unconfigured, 1);
  assert.equal(log.destroyedDevice, 1);
  assert.ok(log.depths.every(target => target.destroyed === 1));
  assert.ok(log.buffers.every(buffer => buffer.destroyed === 1));
  assert.throws(() => renderer.replaceMesh(mesh(0)), /render validation failed/);
  assert.throws(() => renderer.draw(uniforms(), 300, 150), /render validation failed/);
  renderer.dispose();
  assert.equal(log.destroyedDevice, 1);
});

test('startup configure error remains intact even if unconfigure throws', async t => {
  const { canvas, log } = fixture(t, { configureError: true, unconfigureError: true });
  await assert.rejects(makeWebGpuRenderer(canvas, () => mesh(1)), /simulated configure failure/);
  assert.equal(log.unconfigured, 1);
  assert.ok(log.buffers.every(buffer => buffer.destroyed === 1));
  assert.equal(log.destroyedDevice, 1);
});

test('entity-style same-camera redraws submit without re-uploading camera bytes', async t => {
  const { canvas, log } = fixture(t);
  const renderer = await makeWebGpuRenderer(canvas, () => mesh(1));
  const uniformWrites = () => log.writes.filter(({ buffer }) => buffer.label === 'Radio camera uniform').length;
  const camera = uniforms();
  camera[0] = 1;
  renderer.draw(camera, 300, 150);
  const initialUploads = uniformWrites();
  const initialSubmits = log.submitted;
  for (let tick = 0; tick < 96; tick++) {
    renderer.replaceMesh(mesh(1, tick / 100));
    renderer.draw(new Float32Array(camera), 300, 150);
  }
  assert.equal(log.submitted - initialSubmits, 96);
  assert.equal(uniformWrites() - initialUploads, 0);
  renderer.draw(camera, 440, 220);
  assert.equal(uniformWrites(), initialUploads, 'same camera survives resize');
  camera[19] = 0.5;
  renderer.draw(camera, 440, 220);
  camera[18] = -0;
  renderer.draw(camera, 440, 220);
  assert.equal(uniformWrites(), initialUploads + 2, 'reuse caller view safely and preserve signed zero');

  renderer.replaceMesh(mesh(0));
  camera[17] = 0.5;
  renderer.draw(camera, 440, 220);
  assert.equal(uniformWrites(), initialUploads + 2, 'empty draw does not queue or cache a pending camera');
  renderer.replaceMesh(mesh(1));
  renderer.draw(camera, 440, 220);
  assert.equal(uniformWrites(), initialUploads + 3);
  renderer.dispose();
});

test('camera upload retries after a failed write, not after a later failed submit', async t => {
  let failure;
  const { canvas, log } = fixture(t, {
    writeError: buffer => failure === 'camera' && buffer.label === 'Radio camera uniform',
    submitError: () => failure === 'submit',
  });
  const renderer = await makeWebGpuRenderer(canvas, () => mesh(0));
  renderer.replaceMesh(mesh(1));
  const uniformWrites = () => log.writes.filter(({ buffer }) => buffer.label === 'Radio camera uniform').length;
  const camera = uniforms();
  failure = 'camera';
  assert.throws(() => renderer.draw(camera, 300, 150), /simulated write failure/);
  assert.equal(uniformWrites(), 0);
  failure = undefined;
  renderer.draw(camera, 300, 150);
  assert.equal(uniformWrites(), 1, 'first successful upload follows a failed attempt');
  camera[3] = 1.25;
  failure = 'submit';
  assert.throws(() => renderer.draw(camera, 300, 150), /simulated frame submit failure/);
  assert.equal(uniformWrites(), 2, 'new camera bytes were queued before the failure');
  failure = undefined;
  renderer.draw(camera, 300, 150);
  assert.equal(uniformWrites(), 2, 'queue ordering retains new bytes after submit retry');
  assert.equal(log.passes.at(-1).count, 3);
  renderer.dispose();
});

test('alternating small viewports reuse exact depth views without skipping frames', async t => {
  const { canvas, log } = fixture(t);
  const renderer = await makeWebGpuRenderer(canvas, () => mesh(1));
  renderer.draw(uniforms(), 250, 180);
  const initialSubmits = log.submitted;
  const firstView = log.depthViews[0];
  const secondView = log.depthViews[1];
  for (let i = 0; i < 32; i++) {
    const [w, h, expected] = i % 2 === 0 ? [300, 150, firstView] : [250, 180, secondView];
    renderer.draw(uniforms(), w, h);
    const descriptor = log.passes.at(-1).options.depthStencilAttachment;
    assert.equal(descriptor.view, expected, 'use the exact-size view, not only an equal pixel area');
    assert.equal(descriptor.depthLoadOp, 'clear', 'no stale depth across viewport switches');
    assert.equal(descriptor.view.depth.destroyed, 0);
  }
  assert.equal(log.submitted - initialSubmits, 32);
  assert.equal(log.depths.length, 2);
  assert.equal(log.depthViews.length, 2);
  renderer.dispose();
  assert.ok(log.depths.every(target => target.destroyed === 1));
});

test('depth spare is transactional, bounded, and released on empty and loss', async t => {
  let failSubmit = false;
  const { canvas, log, lost } = fixture(t, { submitError: () => failSubmit });
  const renderer = await makeWebGpuRenderer(canvas, () => mesh(1));
  renderer.draw(uniforms(), 250, 180);
  const first = log.depths[0];
  const second = log.depths[1];

  failSubmit = true;
  assert.throws(() => renderer.draw(uniforms(), 300, 150), /frame submit failure/);
  assert.equal(log.depths.length, 2, 'retry can still reuse the prior view');
  assert.equal(first.destroyed, 0);
  assert.equal(second.destroyed, 0);
  assert.throws(() => renderer.draw(uniforms(), 220, 180), /frame submit failure/);
  assert.equal(log.depths[2].destroyed, 1, 'only an uncommitted new allocation is retired');
  failSubmit = false;
  renderer.draw(uniforms(), 300, 150);
  assert.equal(log.depths.length, 3);
  renderer.draw(uniforms(), 220, 180);
  assert.equal(second.destroyed, 1, 'third successful size displaces older spare');
  renderer.draw(uniforms(), 640, 480);
  assert.ok(log.depths.slice(0, -1).every(target => target.destroyed === 1), 'large active viewport keeps no spare');
  renderer.draw(uniforms(), 250, 180);
  assert.equal(log.depths.at(-2).destroyed, 1, 'large previous viewport is not retained');

  renderer.draw(uniforms(), 220, 180);
  renderer.replaceMesh(mesh(0));
  renderer.draw(uniforms(), 220, 180);
  assert.ok(log.depths.every(target => target.destroyed === 1), 'successful clear-only frame releases both');
  renderer.replaceMesh(mesh(1));
  renderer.draw(uniforms(), 220, 180);
  renderer.draw(uniforms(), 250, 180);
  lost.resolve({ message: 'test loss with active and spare' });
  await new Promise(resolve => setImmediate(resolve));
  assert.ok(log.depths.every(target => target.destroyed === 1), 'device loss releases both exactly once');
  renderer.dispose();
  assert.ok(log.depths.every(target => target.destroyed === 1));
});

test('bounded vertex mirroring uploads only the changing suffix of small meshes', async t => {
  const { canvas, log } = fixture(t);
  const n = TRIANGLE * 256;
  const carrier = new Float32Array(n + 7);
  const data = new Float32Array(carrier.buffer, 7 * 4, n).fill(0.25);
  const renderer = await makeWebGpuRenderer(canvas, () => data);
  const buffer = log.buffers.find(b => b.label === 'Radio preview vertices');
  const writes = () => log.writes.filter(w => w.buffer === buffer);
  const resident = new Float32Array(buffer.size / 4);
  resident.set(writes().at(-1).values);
  const before = log.submitted;
  for (let i = 0; i < 64; i++) {
    data.fill(i + 1, n - TRIANGLE);
    assert.equal(renderer.replaceMesh(data), n / 9);
    const write = writes().at(-1);
    assert.equal(write.offset, (n - TRIANGLE) * 4);
    assert.equal(write.floats, TRIANGLE);
    resident.set(write.values, write.offset / 4);
    assert.deepEqual(resident.subarray(0, n), data);
    renderer.draw(uniforms(), 300, 150);
  }
  assert.equal(log.submitted - before, 64);
  assert.equal(writes().slice(1).reduce((sum, w) => sum + w.floats, 0), 64 * TRIANGLE);

  const oldWrites = writes().length;
  renderer.replaceMesh(new Float32Array(data));
  renderer.replaceMesh(data.subarray(0, n - TRIANGLE));
  assert.equal(writes().length, oldWrites, 'same prefix and smaller draw needs no transfer');
  renderer.draw(uniforms(), 300, 150);
  assert.equal(log.passes.at(-1).count, (n - TRIANGLE) / 9);
  renderer.replaceMesh(data);
  assert.equal(writes().at(-1).floats, TRIANGLE, 'regrowth repopulates an untrusted old tail');
  data[n - 2] = -0;
  renderer.replaceMesh(data);
  assert.equal(writes().at(-1).offset, (n - 2) * 4);
  assert.equal(writes().at(-1).floats, 1);
  assert.ok(Object.is(writes().at(-1).values[0], -0));
  renderer.dispose();
});

test('vertex mirror leaves valid bytes on failed updates and drops on empty, large or shared sources', async t => {
  let failWrite = false;
  const { canvas, log } = fixture(t, {
    writeError: buffer => failWrite && buffer.label === 'Radio preview vertices',
  });
  const small = mesh(2);
  const renderer = await makeWebGpuRenderer(canvas, () => small);
  const writes = () => log.writes.filter(w => w.buffer.label === 'Radio preview vertices');
  small[TRIANGLE + 1] = 5;
  failWrite = true;
  assert.throws(() => renderer.replaceMesh(small), /simulated write failure/);
  assert.equal(writes().length, 1);
  assert.equal(renderer.count, 6);
  failWrite = false;
  renderer.replaceMesh(small);
  assert.equal(writes().at(-1).offset, (TRIANGLE + 1) * 4);
  assert.equal(writes().at(-1).floats, 1);
  renderer.replaceMesh(mesh(0));
  renderer.replaceMesh(small);
  assert.equal(writes().at(-1).floats, small.length);
  const big = mesh(Math.ceil(65_537 / TRIANGLE));
  renderer.replaceMesh(big);
  big[big.length - 1] = 3;
  renderer.replaceMesh(big);
  assert.equal(writes().at(-1).offset, 0);
  assert.equal(writes().at(-1).floats, big.length);
  renderer.replaceMesh(small);
  assert.equal(writes().at(-1).floats, small.length);

  const shared = new Float32Array(new SharedArrayBuffer(small.byteLength));
  shared.set(small);
  renderer.replaceMesh(shared);
  renderer.replaceMesh(shared);
  assert.equal(writes().at(-1).floats, shared.length);
  assert.equal(writes().at(-2).floats, shared.length);
  renderer.replaceMesh(small);
  assert.equal(writes().at(-1).floats, small.length, 'shared source did not establish caller-owned mirror');
  renderer.dispose();
});

test('successful clear reclaims large dormant vertices without disturbing failed frames or small reuse', async t => {
  let failSubmit = false;
  const { canvas, log } = fixture(t, { submitError: () => failSubmit });
  const big = mesh(8_192);
  const small = mesh(1);
  const renderer = await makeWebGpuRenderer(canvas, () => big);
  const vertexBuffers = () => log.buffers.filter(b => b.label === 'Radio preview vertices');
  const old = vertexBuffers()[0];
  assert.equal(old.size, 1024 * 1024);
  renderer.replaceMesh(mesh(0));
  assert.equal(old.destroyed, 0, 'no clear frame submitted yet');
  failSubmit = true;
  assert.throws(() => renderer.draw(uniforms(), 300, 150), /frame submit failure/);
  assert.equal(old.destroyed, 0, 'failed clear does not retire resident vertices');
  failSubmit = false;
  renderer.replaceMesh(small);
  renderer.draw(uniforms(), 300, 150);
  assert.equal(log.passes.at(-1).bound, old, 'geometry resumed before a successful clear');
  assert.equal(log.passes.at(-1).count, 3);

  renderer.replaceMesh(mesh(0));
  renderer.draw(uniforms(), 300, 150);
  assert.equal(old.destroyed, 1, 'idle clear reclaims the old large allocation');
  assert.equal(log.passes.at(-1).bound, null);
  assert.equal(log.passes.at(-1).count, null);
  renderer.replaceMesh(small);
  renderer.draw(uniforms(), 300, 150);
  assert.equal(vertexBuffers().length, 2);
  const fresh = vertexBuffers()[1];
  assert.ok(fresh.size < old.size);
  assert.equal(log.passes.at(-1).bound, fresh);
  assert.equal(log.passes.at(-1).count, 3);
  renderer.replaceMesh(mesh(0));
  renderer.draw(uniforms(), 300, 150);
  assert.equal(fresh.destroyed, 0, 'small idle buffer stays reusable');
  renderer.dispose();
  assert.ok(vertexBuffers().every(b => b.destroyed === 1));
});

test('startup normalizes backing dimensions before Rust sets its actual viewport', async t => {
  for (const [initial, extent, limit] of [
    [[2560, 2160], [2048, 1536], 2048],
    [[0, 0], [1, 1], 2048],
    [[1280, 800], [1024, 800], 1024],
    [[640, 360], [640, 360], 2048],
  ]) {
    await t.test(initial.join('x'), async child => {
      const { canvas, log } = fixture(child, { maxTextureDimension2D: limit });
      [canvas.width, canvas.height] = initial;
      const renderer = await makeWebGpuRenderer(canvas, () => mesh(1));
      assert.equal(log.submitted, 1, 'the normalized bootstrap was actually submitted');
      assert.deepEqual([canvas.width, canvas.height], extent);
      assert.deepEqual(log.depths[0].size, extent);
      assert.equal(log.passes[0].count, 3);

      assert.throws(() => renderer.draw(uniforms(), 0, extent[1]), /viewport/);
      assert.throws(() => renderer.draw(uniforms(), limit + 1, extent[1]), /viewport/);
      assert.equal(log.submitted, 1, 'normal draw stays strict');
      renderer.draw(uniforms(), 400, 300);
      assert.deepEqual([canvas.width, canvas.height], [400, 300]);
      assert.equal(log.submitted, 2);
      renderer.dispose();
      assert.ok(log.depths.every(depth => depth.destroyed === 1));
      assert.equal(log.destroyedDevice, 1);
    });
  }
});
