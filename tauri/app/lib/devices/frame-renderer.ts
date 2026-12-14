/**
 * Live canvas renderer, one pass: clear, video quad, `OverlayBuilder` geometry.
 *
 * WebGL2 only: every webview ships it (WebView2, WKWebView, WebKitGTK
 * included), so the one renderer ui-review draws is the one operators run.
 */

import { FPV, MAX_OVERLAY_VERTS, OverlayBuilder, fontAtlasR8, letterbox } from './overlay-builder';

const VIDEO_VS = `#version 300 es
uniform vec2 u_scale;
out vec2 v_uv;
const vec2 P[6] = vec2[6](
    vec2(-1,-1), vec2(1,-1), vec2(-1,1),
    vec2(-1,1),  vec2(1,-1), vec2(1,1));
const vec2 T[6] = vec2[6](
    vec2(0,1), vec2(1,1), vec2(0,0),
    vec2(0,0), vec2(1,1), vec2(1,0));
void main() {
    gl_Position = vec4(P[gl_VertexID] * u_scale, 0.0, 1.0);
    v_uv = T[gl_VertexID];
}`;

const VIDEO_FS = `#version 300 es
precision mediump float;
uniform sampler2D u_tex;
in vec2 v_uv;
out vec4 o;
void main() {
    float g = texture(u_tex, v_uv).r;
    o = vec4(g, g, g, 1.0);
}`;

const OVERLAY_VS = `#version 300 es
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec4 a_color;
layout(location = 3) in float a_shape;
out vec2 v_uv;
out vec4 v_color;
out float v_shape;
void main() {
    gl_Position = vec4(a_pos, 0.0, 1.0);
    v_uv = a_uv;
    v_color = a_color;
    v_shape = a_shape;
}`;

const OVERLAY_FS = `#version 300 es
precision mediump float;
uniform sampler2D u_font;
in vec2 v_uv;
in vec4 v_color;
in float v_shape;
out vec4 o;
void main() {
    vec4 c = v_color;
    float s = v_shape;
    vec2 p = v_uv * 2.0 - 1.0;
    float d = length(p);
    float font_a = texture(u_font, v_uv).r;   // outside the branch: texture() needs uniform control flow for derivatives
    if      (s < 0.5) { }
    else if (s < 1.5) { c.a *= smoothstep(1.0, 0.90, d); }
    else if (s < 2.5) { c.a *= smoothstep(1.0, 0.92, d) * (1.0 - smoothstep(0.82, 0.74, d)); }
    else if (s < 3.5) { c.a *= smoothstep(1.0, 0.0, d); }
    else              { c.a *= font_a; }
    o = c;
}`;

function compile(gl: WebGL2RenderingContext, vs: string, fs: string): WebGLProgram {
    const prog = gl.createProgram()!;
    for (const [type, src] of [[gl.VERTEX_SHADER, vs], [gl.FRAGMENT_SHADER, fs]] as const) {
        const sh = gl.createShader(type)!;
        gl.shaderSource(sh, src);
        gl.compileShader(sh);
        if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) {
            throw new Error(`shader compile: ${gl.getShaderInfoLog(sh)}`);
        }
        gl.attachShader(prog, sh);
    }
    gl.linkProgram(prog);
    if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
        throw new Error(`program link: ${gl.getProgramInfoLog(prog)}`);
    }
    return prog;
}

function r8Texture(gl: WebGL2RenderingContext): WebGLTexture {
    const tex = gl.createTexture()!;
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    return tex;
}

export class FrameRenderer {
    private gl: WebGL2RenderingContext;
    private canvas: HTMLCanvasElement;

    private vidProg: WebGLProgram;
    private vidScaleLoc: WebGLUniformLocation | null;
    private vidTex: WebGLTexture;
    private texW = 0; private texH = 0;

    private ovProg: WebGLProgram;
    private ovVao: WebGLVertexArrayObject;
    private ovVB: WebGLBuffer;
    private fontTex: WebGLTexture;

    readonly overlay = new OverlayBuilder();

    private constructor(canvas: HTMLCanvasElement, gl: WebGL2RenderingContext) {
        this.canvas = canvas;
        this.gl = gl;
        // Rows of a gray frame are `w` bytes, not a multiple of 4 in general.
        gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);

        this.vidProg = compile(gl, VIDEO_VS, VIDEO_FS);
        this.vidScaleLoc = gl.getUniformLocation(this.vidProg, 'u_scale');
        gl.useProgram(this.vidProg);
        gl.uniform1i(gl.getUniformLocation(this.vidProg, 'u_tex'), 0);
        this.vidTex = r8Texture(gl);

        this.ovProg = compile(gl, OVERLAY_VS, OVERLAY_FS);
        gl.useProgram(this.ovProg);
        gl.uniform1i(gl.getUniformLocation(this.ovProg, 'u_font'), 1);

        const font = fontAtlasR8();
        this.fontTex = r8Texture(gl);
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.R8, font.w, font.h, 0, gl.RED, gl.UNSIGNED_BYTE, font.data);

        this.ovVao = gl.createVertexArray()!;
        gl.bindVertexArray(this.ovVao);
        this.ovVB = gl.createBuffer()!;
        gl.bindBuffer(gl.ARRAY_BUFFER, this.ovVB);
        gl.bufferData(gl.ARRAY_BUFFER, MAX_OVERLAY_VERTS * FPV * 4, gl.DYNAMIC_DRAW);
        const stride = FPV * 4;
        gl.enableVertexAttribArray(0); gl.vertexAttribPointer(0, 2, gl.FLOAT, false, stride, 0);
        gl.enableVertexAttribArray(1); gl.vertexAttribPointer(1, 2, gl.FLOAT, false, stride, 8);
        gl.enableVertexAttribArray(2); gl.vertexAttribPointer(2, 4, gl.FLOAT, false, stride, 16);
        gl.enableVertexAttribArray(3); gl.vertexAttribPointer(3, 1, gl.FLOAT, false, stride, 32);
        gl.bindVertexArray(null);

        gl.blendFuncSeparate(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
        gl.clearColor(0.02, 0.02, 0.04, 1);
    }

    static create(canvas: HTMLCanvasElement): FrameRenderer | null {
        const gl = canvas.getContext('webgl2', {
            alpha: false, antialias: false, depth: false, stencil: false,
            premultipliedAlpha: false, preserveDrawingBuffer: false,
        });
        if (!gl) return null;
        try {
            return new FrameRenderer(canvas, gl);
        } catch (e) {
            // Constructor throw (shader compile) would leave the context to GC.
            gl.getExtension('WEBGL_lose_context')?.loseContext();
            throw e;
        }
    }

    resize(pw: number, ph: number) {
        if (this.canvas.width !== pw || this.canvas.height !== ph) {
            this.canvas.width = pw; this.canvas.height = ph;
        }
    }

    uploadFrame(data: Uint8Array, w: number, h: number) {
        const gl = this.gl;
        gl.activeTexture(gl.TEXTURE0);
        gl.bindTexture(gl.TEXTURE_2D, this.vidTex);
        if (w !== this.texW || h !== this.texH) {
            gl.texImage2D(gl.TEXTURE_2D, 0, gl.R8, w, h, 0, gl.RED, gl.UNSIGNED_BYTE, data, 0);
            this.texW = w; this.texH = h;
        } else {
            gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, w, h, gl.RED, gl.UNSIGNED_BYTE, data, 0);
        }
    }

    /** `uploadOverlay` gates only the vertex-buffer write; the draw always
     *  reads what the buffer holds. */
    render(uploadOverlay = true) {
        const gl = this.gl;
        const cw = this.canvas.width, ch = this.canvas.height;
        gl.viewport(0, 0, cw, ch);
        gl.clear(gl.COLOR_BUFFER_BIT);

        if (this.texW > 0) {
            const rect = letterbox(this.texW, this.texH, cw, ch);
            gl.disable(gl.BLEND);
            gl.useProgram(this.vidProg);
            gl.uniform2f(this.vidScaleLoc, rect.w / cw, rect.h / ch);
            gl.activeTexture(gl.TEXTURE0);
            gl.bindTexture(gl.TEXTURE_2D, this.vidTex);
            gl.drawArrays(gl.TRIANGLES, 0, 6);
        }

        const ov = this.overlay;
        if (ov.vertexCount > 0) {
            gl.bindVertexArray(this.ovVao);
            if (uploadOverlay) {
                gl.bindBuffer(gl.ARRAY_BUFFER, this.ovVB);
                gl.bufferSubData(gl.ARRAY_BUFFER, 0, ov.data);
            }
            gl.enable(gl.BLEND);
            gl.useProgram(this.ovProg);
            gl.activeTexture(gl.TEXTURE1);
            gl.bindTexture(gl.TEXTURE_2D, this.fontTex);
            gl.drawArrays(gl.TRIANGLES, 0, ov.vertexCount);
            gl.bindVertexArray(null);
        }
    }

    destroy() {
        const gl = this.gl;
        gl.deleteTexture(this.vidTex);
        gl.deleteTexture(this.fontTex);
        gl.deleteBuffer(this.ovVB);
        gl.deleteVertexArray(this.ovVao);
        gl.deleteProgram(this.vidProg);
        gl.deleteProgram(this.ovProg);
        // Chromium caps live contexts (~16) and drops the oldest; GC frees an unmounted one too late.
        gl.getExtension("WEBGL_lose_context")?.loseContext();
    }
}
