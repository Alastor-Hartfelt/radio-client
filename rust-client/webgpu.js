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

export async function makeWebGpuRenderer(canvas, getVertices, reportDeviceLost) {
  if (!navigator.gpu) throw new Error('WebGPU is unavailable in this browser or context.');
  const adapter = await navigator.gpu.requestAdapter();
  if (!adapter) throw new Error('No WebGPU adapter is available.');
  const device = await adapter.requestDevice();
  const format = navigator.gpu.getPreferredCanvasFormat();
  const uniformSize = 80;
  const depthFormat = 'depth24plus';
  let depth;
  let lostReason;

  try {
    device.pushErrorScope('validation');
    let pipeline, vertices, uniform, camera, context, count, failure;
    try {
      const module = device.createShaderModule({ label: 'Radio terrain shader', code: shader });
      pipeline = await device.createRenderPipelineAsync({
        label: 'Radio terrain pipeline',
        layout: 'auto',
        vertex: {
          module,
          entryPoint: 'vertex',
          buffers: [{
            arrayStride: 36,
            attributes: [0, 1, 2].map(shaderLocation => ({
              shaderLocation, offset: shaderLocation * 12, format: 'float32x3',
            })),
          }],
        },
        fragment: { module, entryPoint: 'fragment', targets: [{ format }] },
        primitive: { topology: 'triangle-list', frontFace: 'ccw', cullMode: 'back' },
        depthStencil: { format: depthFormat, depthWriteEnabled: true, depthCompare: 'less' },
      });
      const mesh = getVertices();
      count = mesh.length / 9;
      vertices = device.createBuffer({
        label: 'Radio terrain vertices', size: mesh.byteLength,
        usage: GPUBufferUsage.VERTEX | GPUBufferUsage.COPY_DST,
      });
      device.queue.writeBuffer(vertices, 0, mesh);
      uniform = device.createBuffer({
        label: 'Radio camera uniform', size: uniformSize,
        usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
      });
      camera = device.createBindGroup({
        layout: pipeline.getBindGroupLayout(0),
        entries: [{ binding: 0, resource: { buffer: uniform } }],
      });
      // Context is acquired last: failures earlier leave the canvas untouched.
      context = canvas.getContext('webgpu');
      if (!context) throw new Error('WebGPU canvas context is unavailable.');
      context.configure({ device, format, alphaMode: 'opaque' });
    } catch (error) {
      failure = error;
    }
    const validation = await device.popErrorScope();
    if (failure) throw failure;
    if (validation) throw new Error('WebGPU validation: ' + validation.message);

    let active = false;
    const whenLost = device.lost.then(info => {
      depth?.destroy();
      lostReason = info.message || 'WebGPU device lost.';
      if (active && info.reason !== 'destroyed') reportDeviceLost(lostReason);
      return lostReason;
    });
    function onGpuError(event) {
      event.preventDefault();
      lostReason = event.error.message;
      if (active) reportDeviceLost(lostReason);
    }
    device.addEventListener('uncapturederror', onGpuError);

    let previousWidth = 0;
    let previousHeight = 0;
    function draw(uniforms, width, height, vertexCount = count) {
      if (lostReason) throw lostReason;
      if (!depth || previousWidth !== width || previousHeight !== height) {
        depth?.destroy();
        depth = device.createTexture({
          label: 'Radio terrain depth',
          size: [width, height],
          format: depthFormat,
          usage: GPUTextureUsage.RENDER_ATTACHMENT,
        });
        previousWidth = width;
        previousHeight = height;
      }
      device.queue.writeBuffer(uniform, 0, uniforms);
      const encoder = device.createCommandEncoder();
      const pass = encoder.beginRenderPass({
        colorAttachments: [{
          view: context.getCurrentTexture().createView(),
          clearValue: { r: 0.39, g: 0.59, b: 0.765, a: 1 },
          loadOp: 'clear', storeOp: 'store',
        }],
        depthStencilAttachment: {
          view: depth.createView(),
          depthClearValue: 1, depthLoadOp: 'clear', depthStoreOp: 'discard',
        },
      });
      pass.setPipeline(pipeline);
      pass.setBindGroup(0, camera);
      pass.setVertexBuffer(0, vertices);
      pass.draw(vertexCount);
      pass.end();
      device.queue.submit([encoder.finish()]);
    }

    // Exercise context, texture, command encoding and queue before claiming
    // this backend. Adapter acquisition alone doesn't prove the device works.
    device.pushErrorScope('validation');
    draw(new Float32Array(uniformSize / 4), canvas.width, canvas.height, 0);
    const startError = await Promise.race([
      device.popErrorScope(),
      whenLost.then(reason => new Error(reason)),
    ]);
    if (startError) throw new Error('WebGPU initial render: ' + startError.message);
    let timer;
    try {
      await Promise.race([
        device.queue.onSubmittedWorkDone(),
        whenLost.then(reason => { throw new Error(reason); }),
        new Promise((_, reject) => {
          timer = setTimeout(() => reject(new Error('WebGPU did not complete its initial frame.')), 5000);
        }),
      ]);
    } finally {
      clearTimeout(timer);
    }
    if (lostReason) throw new Error(lostReason);
    active = true;
    return { count, dispose: () => device.destroy(), draw };
  } catch (error) {
    device.destroy();
    throw error;
  }
}
