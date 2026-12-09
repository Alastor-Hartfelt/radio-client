// Browser GPU glue only. World, mesh data, camera/projection and input remain Rust.
const shader = `
struct Camera {
  view: mat4x4<f32>,
  scale: vec2<f32>,
  depth: vec2<f32>,
}
@group(0) @binding(0) var<uniform> camera: Camera;

struct VertexOutput {
  @builtin(position) position: vec4<f32>,
  @location(0) color: vec3<f32>,
}

@vertex fn vertex(
  @location(0) position: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) color: vec3<f32>,
) -> VertexOutput {
  let p = (camera.view * vec4<f32>(position, 1.0)).xyz;
  let light = 0.62 + 0.38 * max(dot(normal, normalize(vec3<f32>(0.5, 1.0, 0.35))), 0.0);
  return VertexOutput(
    vec4<f32>(p.xy * camera.scale, p.z * camera.depth.x + camera.depth.y, p.z),
    color * light,
  );
}

@fragment fn fragment(input: VertexOutput) -> @location(0) vec4<f32> {
  return vec4<f32>(input.color, 1.0);
}
`;


const VERTEX_FLOATS = 9;
const FLOAT_BYTES = Float32Array.BYTES_PER_ELEMENT;
// CPU mirrors are only for small, fixed-size, non-shared upload sources.
const MAX_MIRRORED_VERTEX_FLOATS = 65_536;
// A successfully cleared scene may stay idle indefinitely. Keep modest
// allocations reusable, but do not pin a formerly large mesh on that page.
const MAX_EMPTY_VERTEX_BYTES = 512 * 1024;
const UNIFORM_FLOATS = 20;
const STRIDE = VERTEX_FLOATS * Float32Array.BYTES_PER_ELEMENT;
const UNIFORM_BYTES = UNIFORM_FLOATS * Float32Array.BYTES_PER_ELEMENT;
const DEPTH_FORMAT = 'depth24plus';
// Keep one small prior depth size for back-and-forth layout changes.
// Pixel count bounds the spare without assuming depth24plus storage bytes.
const MAX_SPARE_DEPTH_PIXELS = 65_536;
const MAX_CANVAS_WIDTH = 2048;
const MAX_CANVAS_HEIGHT = 1536;
// Same frame-wide preview budget used by Rust: 65,536 quads with 6 vertices.
export const MAX_PREVIEW_MESH_BYTES = 65_536 * 6 * STRIDE;

function sameDepthSize(target, width, height) {
  return target?.width === width && target.height === height;
}

function smallDepth(target) {
  return target !== undefined && target.width * target.height <= MAX_SPARE_DEPTH_PIXELS;
}

function asError(reason) {
  return reason instanceof Error ? reason : new Error(String(reason));
}

// Driver loss can race with cleanup. Always attempt each release, and never
// let teardown replace the error that made the renderer unusable.
function cleanup(operation) {
  try { operation(); } catch { /* best effort after loss */ }
}
function retire(resource) {
  if (resource) cleanup(() => resource.destroy());
}

export async function makeWebGpuRenderer(canvas, getVertices, onRuntimeFailure = () => {}, options = {}) {
  const startupTimeoutMs = options.startupTimeoutMs ?? 5000;
  if (!Number.isFinite(startupTimeoutMs) || startupTimeoutMs <= 0 || startupTimeoutMs > 15000) {
    throw new RangeError('Invalid WebGPU startup timeout.');
  }
  const gpu = globalThis.navigator?.gpu;
  if (!gpu) throw new Error('WebGPU is unavailable in this browser or context.');

  let device, context, pipeline, uniformBuffer, camera, vertexBuffer, depthTarget, spareDepth;
  // The input is a transient caller-owned Float32Array. Stage a bounded
  // copy and retain only bytes successfully sent to this device's buffer.
  const candidateCamera = new Float32Array(UNIFORM_FLOATS);
  const uploadedCamera = new Float32Array(UNIFORM_FLOATS);
  let cameraUploaded = false;
  let vertexMirror;
  let mirroredFloats = 0;
  let capacity = 0;
  let count = 0;
  let maxBytes = 0;
  let disposed = false;
  let ready = false;
  let failure;
  let rejectStartup;
  const startupFailure = new Promise((_, reject) => { rejectStartup = reject; });

  function release() {
    if (disposed) return;
    disposed = true;
    const oldContext = context;
    const oldDevice = device;
    const oldDepth = depthTarget?.texture;
    const oldSpareDepth = spareDepth?.texture;
    const oldVertices = vertexBuffer;
    const oldUniforms = uniformBuffer;
    // Rust can still retain the detached callbacks; do not let them retain
    // GPU references after dispose or device loss.
    context = device = pipeline = uniformBuffer = camera = vertexBuffer = depthTarget = spareDepth = undefined;
    if (oldDevice) cleanup(() => oldDevice.removeEventListener('uncapturederror', onGpuError));
    if (oldContext) cleanup(() => oldContext.unconfigure());
    retire(oldDepth);
    retire(oldSpareDepth);
    vertexMirror = undefined;
    mirroredFloats = 0;
    retire(oldVertices);
    retire(oldUniforms);
    retire(oldDevice);
  }

  function fail(reason) {
    if (failure || disposed) return;
    failure = asError(reason);
    if (!ready) {
      rejectStartup(failure);
      return;
    }
    release();
    onRuntimeFailure(failure.message);
  }

  function onGpuError(event) {
    event.preventDefault();
    fail(event.error.message || 'WebGPU rejected a render operation.');
  }

  function assertUsable() {
    if (failure) throw failure;
    if (disposed) throw new Error('WebGPU renderer has been disposed.');
  }

  function replaceMesh(mesh) {
    assertUsable();
    if (!(mesh instanceof Float32Array) || mesh.length % (VERTEX_FLOATS * 3) !== 0) {
      throw new TypeError('WebGPU mesh must be a Float32Array of complete triangles.');
    }
    if (mesh.byteLength > maxBytes) {
      throw new RangeError('WebGPU mesh exceeds the display upload budget.');
    }
    const needed = mesh.byteLength;
    const mirrorEligible = mesh.length <= MAX_MIRRORED_VERTEX_FLOATS
      && mesh.buffer instanceof ArrayBuffer && !mesh.buffer.resizable;
    const canCompare = mirrorEligible && needed <= capacity && vertexMirror !== undefined;
    let first = canCompare ? mesh.length : 0;
    let end = canCompare ? 0 : mesh.length;
    for (let i = 0; i < mesh.length; i++) {
      const value = mesh[i];
      if (!Number.isFinite(value)) throw new TypeError('WebGPU mesh contains a non-finite vertex.');
      if (canCompare && (i >= mirroredFloats || !Object.is(value, vertexMirror[i]))) {
        first = Math.min(first, i);
        end = i + 1;
      }
    }
    if (mesh.length === 0) {
      count = 0; // Never write, allocate or bind a zero-byte vertex buffer.
      vertexMirror = undefined;
      mirroredFloats = 0;
      return count;
    }

    const nextMirror = mirrorEligible
      ? (vertexMirror && vertexMirror.length >= mesh.length ? vertexMirror : new Float32Array(mesh.length))
      : undefined;
    let changed;
    if (needed > capacity) {
      const size = Math.min(maxBytes, 2 ** Math.ceil(Math.log2(needed)));
      const replacement = device.createBuffer({
        label: 'Radio preview vertices',
        size,
        usage: GPUBufferUsage.VERTEX | GPUBufferUsage.COPY_DST,
      });
      try {
        device.queue.writeBuffer(replacement, 0, mesh);
      } catch (error) {
        retire(replacement);
        throw error;
      }
      const previous = vertexBuffer;
      vertexBuffer = replacement;
      capacity = size;
      retire(previous);
    } else if (first < end) {
      // Narrow the typed view before passing it across WebGPU's copy boundary.
      changed = first === 0 && end === mesh.length ? mesh
        : new Float32Array(mesh.buffer, mesh.byteOffset + first * FLOAT_BYTES, end - first);
      device.queue.writeBuffer(vertexBuffer, first * FLOAT_BYTES, changed);
    }
    if (nextMirror) {
      if (!canCompare || nextMirror !== vertexMirror) nextMirror.set(mesh);
      else if (changed) nextMirror.set(changed, first);
    }
    vertexMirror = nextMirror;
    mirroredFloats = nextMirror ? mesh.length : 0;
    count = mesh.length / VERTEX_FLOATS;
    return count;
  }

  function draw(uniforms, width, height) {
    assertUsable();
    if (!(uniforms instanceof Float32Array) || uniforms.length !== UNIFORM_FLOATS) {
      throw new TypeError('Invalid WebGPU camera uniforms.');
    }
    let cameraDirty = !cameraUploaded;
    for (let i = 0; i < UNIFORM_FLOATS; i++) {
      const value = uniforms[i];
      if (!Number.isFinite(value)) throw new TypeError('Invalid WebGPU camera uniforms.');
      candidateCamera[i] = value;
      // Compare f32 values exactly, including the sign of zero.
      cameraDirty ||= !Object.is(value, uploadedCamera[i]);
    }
    const maxWidth = Math.min(MAX_CANVAS_WIDTH, device.limits.maxTextureDimension2D);
    const maxHeight = Math.min(MAX_CANVAS_HEIGHT, device.limits.maxTextureDimension2D);
    if (!Number.isInteger(width) || !Number.isInteger(height)
        || width <= 0 || height <= 0 || width > maxWidth || height > maxHeight) {
      throw new RangeError('WebGPU viewport exceeds the preview size budget.');
    }
    if (canvas.width !== width) canvas.width = width;
    if (canvas.height !== height) canvas.height = height;
    const drawsGeometry = count > 0;
    const otherSize = drawsGeometry && !sameDepthSize(depthTarget, width, height);
    const reusedDepth = otherSize && sameDepthSize(spareDepth, width, height) ? spareDepth : undefined;
    let pendingDepth;
    try {
      if (otherSize && !reusedDepth) {
        const texture = device.createTexture({
          label: 'Radio preview depth',
          size: [width, height],
          format: DEPTH_FORMAT,
          usage: GPUTextureUsage.RENDER_ATTACHMENT,
        });
        try {
          pendingDepth = { texture, view: texture.createView(), width, height };
        } catch (error) {
          retire(texture);
          throw error;
        }
      }

      if (drawsGeometry && cameraDirty) {
        device.queue.writeBuffer(uniformBuffer, 0, candidateCamera);
        // Queue writes are independent of render submission. A synchronous
        // write failure leaves the cache cold; a subsequent submit failure
        // does not undo bytes already enqueued to this same buffer.
        uploadedCamera.set(candidateCamera);
        cameraUploaded = true;
      }
      const encoder = device.createCommandEncoder();
      const descriptor = {
        colorAttachments: [{
          view: context.getCurrentTexture().createView(),
          clearValue: { r: 0.39, g: 0.59, b: 0.765, a: 1 },
          loadOp: 'clear',
          storeOp: 'store',
        }],
      };
      if (drawsGeometry) {
        descriptor.depthStencilAttachment = {
          view: (pendingDepth ?? reusedDepth ?? depthTarget).view,
          depthClearValue: 1,
          depthLoadOp: 'clear',
          depthStoreOp: 'discard',
        };
      }
      const pass = encoder.beginRenderPass(descriptor);
      if (drawsGeometry) {
        pass.setPipeline(pipeline);
        pass.setBindGroup(0, camera);
        pass.setVertexBuffer(0, vertexBuffer);
        pass.draw(count);
      }
      pass.end();
      device.queue.submit([encoder.finish()]);
    } catch (error) {
      // A failed resize frame owns only the tentative allocation. Safe
      // retries at the previous size can keep using the existing depth view.
      retire(pendingDepth?.texture);
      throw error;
    }
    if (!drawsGeometry) {
      retire(depthTarget?.texture);
      retire(spareDepth?.texture);
      depthTarget = spareDepth = undefined;
      if (capacity > MAX_EMPTY_VERTEX_BYTES) {
        const previousVertices = vertexBuffer;
        vertexBuffer = undefined;
        capacity = 0;
        retire(previousVertices);
      }
    } else if (pendingDepth || reusedDepth) {
      // Change ownership only after a successful submit. Only two small
      // targets may coexist across frames; large sizes always retire prior depth.
      const previous = depthTarget;
      const previousSpare = spareDepth;
      depthTarget = pendingDepth ?? reusedDepth;
      spareDepth = smallDepth(depthTarget) && smallDepth(previous) ? previous : undefined;
      if (previousSpare !== depthTarget) retire(previousSpare?.texture);
      if (previous !== spareDepth) retire(previous?.texture);
    }
  }

  async function initialize() {
    const adapter = await gpu.requestAdapter();
    assertUsable();
    if (!adapter) throw new Error('No WebGPU adapter is available.');
    const requested = await adapter.requestDevice();
    if (disposed || failure) {
      retire(requested); // A timed-out request may still complete later.
      assertUsable();
    }
    device = requested;
    device.addEventListener('uncapturederror', onGpuError);
    void device.lost.then(info => fail(info.message || 'WebGPU device lost.'));
    maxBytes = Math.floor(Math.min(MAX_PREVIEW_MESH_BYTES, device.limits.maxBufferSize) / 4) * 4;
    if (maxBytes < UNIFORM_BYTES) throw new Error('WebGPU device cannot allocate preview buffers.');

    const format = gpu.getPreferredCanvasFormat();
    device.pushErrorScope('validation');
    try {
      const vertexModule = device.createShaderModule({ label: 'Radio preview shader', code: shader });
      const preparedPipeline = await requested.createRenderPipelineAsync({
        label: 'Radio preview pipeline',
        layout: 'auto',
        vertex: {
          module: vertexModule,
          entryPoint: 'vertex',
          buffers: [{
            arrayStride: STRIDE,
            attributes: [0, 1, 2].map(shaderLocation => ({
              shaderLocation, offset: shaderLocation * 12, format: 'float32x3',
            })),
          }],
        },
        fragment: { module: vertexModule, entryPoint: 'fragment', targets: [{ format }] },
        primitive: { topology: 'triangle-list', frontFace: 'ccw', cullMode: 'back' },
        depthStencil: { format: DEPTH_FORMAT, depthWriteEnabled: true, depthCompare: 'less' },
      });
      assertUsable();
      pipeline = preparedPipeline;
      uniformBuffer = device.createBuffer({
        label: 'Radio camera uniform',
        size: UNIFORM_BYTES,
        usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
      });
      camera = device.createBindGroup({
        layout: pipeline.getBindGroupLayout(0),
        entries: [{ binding: 0, resource: { buffer: uniformBuffer } }],
      });
      replaceMesh(getVertices());
      // Acquire only after prior steps, so early failures don't claim canvas.
      context = canvas.getContext('webgpu');
      if (!context) throw new Error('WebGPU canvas context is unavailable.');
      context.configure({ device, format, alphaMode: 'opaque' });
      // Actually submit work before declaring the backend viable.
      // Existing canvas attributes may be zero or oversized before Rust
      // measures the viewport. Normalize only this bootstrap submission;
      // the public draw path still rejects invalid viewport requests.
      const limit = requested.limits.maxTextureDimension2D;
      const initialWidth = Math.max(1, Math.min(canvas.width, MAX_CANVAS_WIDTH, limit));
      const initialHeight = Math.max(1, Math.min(canvas.height, MAX_CANVAS_HEIGHT, limit));
      draw(new Float32Array(UNIFORM_FLOATS), initialWidth, initialHeight);
    } finally {
      const validation = await requested.popErrorScope();
      if (validation) throw new Error('WebGPU startup validation: ' + validation.message);
    }
    assertUsable();
    await requested.queue.onSubmittedWorkDone();
    assertUsable();
  }

  const timeout = setTimeout(() => fail(new Error('WebGPU startup did not finish in time.')), startupTimeoutMs);
  try {
    await Promise.race([initialize(), startupFailure]);
    assertUsable();
    ready = true;
    return { draw, replaceMesh, get count() { return count; }, dispose: release };
  } catch (error) {
    release();
    throw error;
  } finally {
    clearTimeout(timeout);
  }
}

