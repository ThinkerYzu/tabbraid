//! EGL and OpenGL ES 3.0 entry points for the native WebGL backend (webgl.rs, GAPS B169), linked
//! with libEGL and libGLESv2. Linux loads the host driver on the first WebGL request.
//! macOS has no driver for this backend.
#![allow(non_snake_case, dead_code, clippy::too_many_arguments)]

use std::ffi::c_void;

#[cfg(target_os = "linux")]
use {libloading::Library, std::sync::LazyLock};

macro_rules! driver_functions {
    ($table:ident, $driver:ident, $link:literal, $soname:literal; $(pub fn $fn:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?;)*) => {
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        #[link(name = $link)]
        unsafe extern "C" {
            $(pub fn $fn($($arg: $ty),*) $(-> $ret)?;)*
        }

        #[cfg(target_os = "linux")]
        struct $table {
            _library: Library,
            $($fn: unsafe extern "C" fn($($ty),*) $(-> $ret)?,)*
        }

        #[cfg(target_os = "linux")]
        impl $table {
            fn load() -> Result<Self, libloading::Error> {
                // These declarations use the ABI of the named system library.
                unsafe {
                    let library = Library::new($soname)?;
                    Ok(Self {
                        $($fn: *library.get(concat!(stringify!($fn), "\0").as_bytes())?,)*
                        _library: library,
                    })
                }
            }
        }

        $(
            #[cfg(target_os = "linux")]
            pub unsafe fn $fn($($arg: $ty),*) $(-> $ret)? {
                // WebGL initializes both libraries before creating any context.
                unsafe { ($driver.as_ref().expect("WebGL driver initialized").$fn)($($arg),*) }
            }
            #[cfg(target_os = "macos")]
            #[allow(unused_variables)]
            pub unsafe fn $fn($($arg: $ty),*) $(-> $ret)? {
                unreachable!("WebGL context creation requires a driver")
            }
        )*

        #[cfg(target_os = "linux")]
        static $driver: LazyLock<Result<$table, libloading::Error>> = LazyLock::new($table::load);
    };
}

pub fn init_driver() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        EGL.as_ref().map_err(|error| format!("libEGL.so.1: {error}"))?;
        GLES.as_ref().map_err(|error| format!("libGLESv2.so.2: {error}"))?;
    }
    #[cfg(target_os = "macos")]
    return Err("the standalone EGL/GLES driver is unavailable on macOS".into());
    #[cfg(not(target_os = "macos"))]
    Ok(())
}

pub type GLenum = u32;
pub type GLuint = u32;
pub type GLint = i32;
pub type GLsizei = i32;
pub type GLfloat = f32;
pub type GLboolean = u8;
pub type GLbitfield = u32;
pub type GLintptr = isize;
pub type GLsizeiptr = isize;
pub type GLint64 = i64;
pub type GLuint64 = u64;
pub type GLsync = *const c_void;
pub type EGLDisplay = *mut c_void;
pub type EGLConfig = *mut c_void;
pub type EGLContext = *mut c_void;
pub type EGLSurface = *mut c_void;
pub type EGLint = i32;

pub const EGL_PLATFORM_SURFACELESS_MESA: EGLenum = 0x31DD;
pub type EGLenum = u32;
pub const EGL_NONE: EGLint = 0x3038;
pub const EGL_RENDERABLE_TYPE: EGLint = 0x3040;
pub const EGL_SURFACE_TYPE: EGLint = 0x3033;
pub const EGL_OPENGL_ES3_BIT: EGLint = 0x40;
pub const EGL_OPENGL_ES_API: EGLenum = 0x30A0;
pub const EGL_CONTEXT_MAJOR_VERSION: EGLint = 0x3098;
pub const EGL_CONTEXT_MINOR_VERSION: EGLint = 0x30FB;
pub const EGL_CONTEXT_OPENGL_ROBUST_ACCESS: EGLint = 0x31B2;

driver_functions! { Egl, EGL, "EGL", "libEGL.so.1";
    pub fn eglGetPlatformDisplay(platform: EGLenum, native: *mut c_void, attribs: *const isize) -> EGLDisplay;
    pub fn eglInitialize(dpy: EGLDisplay, major: *mut EGLint, minor: *mut EGLint) -> u32;
    pub fn eglBindAPI(api: EGLenum) -> u32;
    pub fn eglChooseConfig(dpy: EGLDisplay, attribs: *const EGLint, configs: *mut EGLConfig, size: EGLint, n: *mut EGLint) -> u32;
    pub fn eglCreateContext(dpy: EGLDisplay, config: EGLConfig, share: EGLContext, attribs: *const EGLint) -> EGLContext;
    pub fn eglDestroyContext(dpy: EGLDisplay, ctx: EGLContext) -> u32;
    pub fn eglGetError() -> EGLint;
    pub fn eglMakeCurrent(dpy: EGLDisplay, draw: EGLSurface, read: EGLSurface, ctx: EGLContext) -> u32;
}

driver_functions! { Gles, GLES, "GLESv2", "libGLESv2.so.2";
    pub fn glActiveTexture(texture: GLenum);
    pub fn glAttachShader(program: GLuint, shader: GLuint);
    pub fn glBindAttribLocation(program: GLuint, index: GLuint, name: *const i8);
    pub fn glBindBuffer(target: GLenum, buffer: GLuint);
    pub fn glBindFramebuffer(target: GLenum, fb: GLuint);
    pub fn glBindRenderbuffer(target: GLenum, rb: GLuint);
    pub fn glBindTexture(target: GLenum, tex: GLuint);
    pub fn glBlendColor(r: GLfloat, g: GLfloat, b: GLfloat, a: GLfloat);
    pub fn glBlendEquation(mode: GLenum);
    pub fn glBlendEquationSeparate(rgb: GLenum, alpha: GLenum);
    pub fn glBlendFunc(s: GLenum, d: GLenum);
    pub fn glBlendFuncSeparate(sr: GLenum, dr: GLenum, sa: GLenum, da: GLenum);
    pub fn glBufferData(target: GLenum, size: GLsizeiptr, data: *const c_void, usage: GLenum);
    pub fn glBufferSubData(target: GLenum, offset: GLintptr, size: GLsizeiptr, data: *const c_void);
    pub fn glCheckFramebufferStatus(target: GLenum) -> GLenum;
    pub fn glClear(mask: GLbitfield);
    pub fn glClearColor(r: GLfloat, g: GLfloat, b: GLfloat, a: GLfloat);
    pub fn glClearDepthf(d: GLfloat);
    pub fn glClearStencil(s: GLint);
    pub fn glColorMask(r: GLboolean, g: GLboolean, b: GLboolean, a: GLboolean);
    pub fn glCompileShader(shader: GLuint);
    pub fn glCompressedTexImage2D(t: GLenum, l: GLint, f: GLenum, w: GLsizei, h: GLsizei, b: GLint, size: GLsizei, data: *const c_void);
    pub fn glCompressedTexSubImage2D(t: GLenum, l: GLint, x: GLint, y: GLint, w: GLsizei, h: GLsizei, f: GLenum, size: GLsizei, data: *const c_void);
    pub fn glCompressedTexImage3D(t: GLenum, l: GLint, f: GLenum, w: GLsizei, h: GLsizei, d: GLsizei, b: GLint, size: GLsizei, data: *const c_void);
    pub fn glCompressedTexSubImage3D(t: GLenum, l: GLint, x: GLint, y: GLint, z: GLint, w: GLsizei, h: GLsizei, d: GLsizei, f: GLenum, size: GLsizei, data: *const c_void);
    pub fn glCopyTexImage2D(t: GLenum, l: GLint, f: GLenum, x: GLint, y: GLint, w: GLsizei, h: GLsizei, b: GLint);
    pub fn glCopyTexSubImage2D(t: GLenum, l: GLint, xo: GLint, yo: GLint, x: GLint, y: GLint, w: GLsizei, h: GLsizei);
    pub fn glCopyTexSubImage3D(t: GLenum, l: GLint, xo: GLint, yo: GLint, zo: GLint, x: GLint, y: GLint, w: GLsizei, h: GLsizei);
    pub fn glCreateProgram() -> GLuint;
    pub fn glCreateShader(kind: GLenum) -> GLuint;
    pub fn glCullFace(mode: GLenum);
    pub fn glDeleteBuffers(n: GLsizei, names: *const GLuint);
    pub fn glDeleteFramebuffers(n: GLsizei, names: *const GLuint);
    pub fn glDeleteProgram(p: GLuint);
    pub fn glDeleteRenderbuffers(n: GLsizei, names: *const GLuint);
    pub fn glDeleteShader(s: GLuint);
    pub fn glDeleteTextures(n: GLsizei, names: *const GLuint);
    pub fn glDepthFunc(f: GLenum);
    pub fn glDepthMask(m: GLboolean);
    pub fn glDepthRangef(n: GLfloat, f: GLfloat);
    pub fn glDetachShader(p: GLuint, s: GLuint);
    pub fn glDisable(cap: GLenum);
    pub fn glDisableVertexAttribArray(i: GLuint);
    pub fn glDrawArrays(mode: GLenum, first: GLint, count: GLsizei);
    pub fn glDrawElements(mode: GLenum, count: GLsizei, ty: GLenum, offset: *const c_void);
    pub fn glEnable(cap: GLenum);
    pub fn glEnableVertexAttribArray(i: GLuint);
    pub fn glFinish();
    pub fn glFlush();
    pub fn glFramebufferRenderbuffer(t: GLenum, a: GLenum, rt: GLenum, rb: GLuint);
    pub fn glFramebufferTexture2D(t: GLenum, a: GLenum, tt: GLenum, tex: GLuint, l: GLint);
    pub fn glFrontFace(mode: GLenum);
    pub fn glGenBuffers(n: GLsizei, out: *mut GLuint);
    pub fn glGenFramebuffers(n: GLsizei, out: *mut GLuint);
    pub fn glGenRenderbuffers(n: GLsizei, out: *mut GLuint);
    pub fn glGenTextures(n: GLsizei, out: *mut GLuint);
    pub fn glGenerateMipmap(t: GLenum);
    pub fn glGetActiveAttrib(p: GLuint, i: GLuint, bufsize: GLsizei, len: *mut GLsizei, size: *mut GLint, ty: *mut GLenum, name: *mut i8);
    pub fn glGetActiveUniform(p: GLuint, i: GLuint, bufsize: GLsizei, len: *mut GLsizei, size: *mut GLint, ty: *mut GLenum, name: *mut i8);
    pub fn glGetAttachedShaders(p: GLuint, max: GLsizei, count: *mut GLsizei, out: *mut GLuint);
    pub fn glGetAttribLocation(p: GLuint, name: *const i8) -> GLint;
    pub fn glGetBooleanv(p: GLenum, out: *mut GLboolean);
    pub fn glGetBufferParameteriv(t: GLenum, p: GLenum, out: *mut GLint);
    pub fn glGetBufferParameteri64v(t: GLenum, p: GLenum, out: *mut GLint64);
    pub fn glGetError() -> GLenum;
    pub fn glGetFloatv(p: GLenum, out: *mut GLfloat);
    pub fn glGetFramebufferAttachmentParameteriv(t: GLenum, a: GLenum, p: GLenum, out: *mut GLint);
    pub fn glGetIntegerv(p: GLenum, out: *mut GLint);
    pub fn glGetInteger64v(p: GLenum, out: *mut GLint64);
    pub fn glGetIntegeri_v(p: GLenum, i: GLuint, out: *mut GLint);
    pub fn glGetInteger64i_v(p: GLenum, i: GLuint, out: *mut GLint64);
    pub fn glGetProgramiv(p: GLuint, n: GLenum, out: *mut GLint);
    pub fn glGetProgramInfoLog(p: GLuint, size: GLsizei, len: *mut GLsizei, out: *mut i8);
    pub fn glGetRenderbufferParameteriv(t: GLenum, p: GLenum, out: *mut GLint);
    pub fn glGetShaderiv(s: GLuint, p: GLenum, out: *mut GLint);
    pub fn glGetShaderInfoLog(s: GLuint, size: GLsizei, len: *mut GLsizei, out: *mut i8);
    pub fn glGetShaderPrecisionFormat(s: GLenum, p: GLenum, range: *mut GLint, precision: *mut GLint);
    pub fn glGetShaderSource(s: GLuint, size: GLsizei, len: *mut GLsizei, out: *mut i8);
    pub fn glGetString(n: GLenum) -> *const u8;
    pub fn glGetStringi(n: GLenum, i: GLuint) -> *const u8;
    pub fn glGetTexParameterfv(t: GLenum, p: GLenum, out: *mut GLfloat);
    pub fn glGetTexParameteriv(t: GLenum, p: GLenum, out: *mut GLint);
    pub fn glGetUniformfv(p: GLuint, l: GLint, out: *mut GLfloat);
    pub fn glGetUniformiv(p: GLuint, l: GLint, out: *mut GLint);
    pub fn glGetUniformuiv(p: GLuint, l: GLint, out: *mut GLuint);
    pub fn glGetUniformLocation(p: GLuint, name: *const i8) -> GLint;
    pub fn glGetVertexAttribfv(i: GLuint, p: GLenum, out: *mut GLfloat);
    pub fn glGetVertexAttribiv(i: GLuint, p: GLenum, out: *mut GLint);
    pub fn glGetVertexAttribIiv(i: GLuint, p: GLenum, out: *mut GLint);
    pub fn glGetVertexAttribIuiv(i: GLuint, p: GLenum, out: *mut GLuint);
    pub fn glGetVertexAttribPointerv(i: GLuint, p: GLenum, out: *mut *mut c_void);
    pub fn glHint(t: GLenum, m: GLenum);
    pub fn glIsBuffer(n: GLuint) -> GLboolean;
    pub fn glIsEnabled(c: GLenum) -> GLboolean;
    pub fn glIsFramebuffer(n: GLuint) -> GLboolean;
    pub fn glIsProgram(n: GLuint) -> GLboolean;
    pub fn glIsRenderbuffer(n: GLuint) -> GLboolean;
    pub fn glIsShader(n: GLuint) -> GLboolean;
    pub fn glIsTexture(n: GLuint) -> GLboolean;
    pub fn glLineWidth(w: GLfloat);
    pub fn glLinkProgram(p: GLuint);
    pub fn glPixelStorei(p: GLenum, v: GLint);
    pub fn glPolygonOffset(f: GLfloat, u: GLfloat);
    pub fn glReadPixels(x: GLint, y: GLint, w: GLsizei, h: GLsizei, f: GLenum, t: GLenum, out: *mut c_void);
    pub fn glRenderbufferStorage(t: GLenum, f: GLenum, w: GLsizei, h: GLsizei);
    pub fn glRenderbufferStorageMultisample(t: GLenum, s: GLsizei, f: GLenum, w: GLsizei, h: GLsizei);
    pub fn glSampleCoverage(v: GLfloat, i: GLboolean);
    pub fn glScissor(x: GLint, y: GLint, w: GLsizei, h: GLsizei);
    pub fn glShaderSource(s: GLuint, n: GLsizei, src: *const *const i8, len: *const GLint);
    pub fn glStencilFunc(f: GLenum, r: GLint, m: GLuint);
    pub fn glStencilFuncSeparate(face: GLenum, f: GLenum, r: GLint, m: GLuint);
    pub fn glStencilMask(m: GLuint);
    pub fn glStencilMaskSeparate(face: GLenum, m: GLuint);
    pub fn glStencilOp(a: GLenum, b: GLenum, c: GLenum);
    pub fn glStencilOpSeparate(face: GLenum, a: GLenum, b: GLenum, c: GLenum);
    pub fn glTexImage2D(t: GLenum, l: GLint, ifmt: GLint, w: GLsizei, h: GLsizei, b: GLint, f: GLenum, ty: GLenum, data: *const c_void);
    pub fn glTexImage3D(t: GLenum, l: GLint, ifmt: GLint, w: GLsizei, h: GLsizei, d: GLsizei, b: GLint, f: GLenum, ty: GLenum, data: *const c_void);
    pub fn glTexParameterf(t: GLenum, p: GLenum, v: GLfloat);
    pub fn glTexParameteri(t: GLenum, p: GLenum, v: GLint);
    pub fn glTexSubImage2D(t: GLenum, l: GLint, x: GLint, y: GLint, w: GLsizei, h: GLsizei, f: GLenum, ty: GLenum, data: *const c_void);
    pub fn glTexSubImage3D(t: GLenum, l: GLint, x: GLint, y: GLint, z: GLint, w: GLsizei, h: GLsizei, d: GLsizei, f: GLenum, ty: GLenum, data: *const c_void);
    pub fn glTexStorage2D(t: GLenum, l: GLsizei, f: GLenum, w: GLsizei, h: GLsizei);
    pub fn glTexStorage3D(t: GLenum, l: GLsizei, f: GLenum, w: GLsizei, h: GLsizei, d: GLsizei);
    pub fn glUniform1fv(l: GLint, n: GLsizei, v: *const GLfloat);
    pub fn glUniform2fv(l: GLint, n: GLsizei, v: *const GLfloat);
    pub fn glUniform3fv(l: GLint, n: GLsizei, v: *const GLfloat);
    pub fn glUniform4fv(l: GLint, n: GLsizei, v: *const GLfloat);
    pub fn glUniform1iv(l: GLint, n: GLsizei, v: *const GLint);
    pub fn glUniform2iv(l: GLint, n: GLsizei, v: *const GLint);
    pub fn glUniform3iv(l: GLint, n: GLsizei, v: *const GLint);
    pub fn glUniform4iv(l: GLint, n: GLsizei, v: *const GLint);
    pub fn glUniform1uiv(l: GLint, n: GLsizei, v: *const GLuint);
    pub fn glUniform2uiv(l: GLint, n: GLsizei, v: *const GLuint);
    pub fn glUniform3uiv(l: GLint, n: GLsizei, v: *const GLuint);
    pub fn glUniform4uiv(l: GLint, n: GLsizei, v: *const GLuint);
    pub fn glUniformMatrix2fv(l: GLint, n: GLsizei, t: GLboolean, v: *const GLfloat);
    pub fn glUniformMatrix3fv(l: GLint, n: GLsizei, t: GLboolean, v: *const GLfloat);
    pub fn glUniformMatrix4fv(l: GLint, n: GLsizei, t: GLboolean, v: *const GLfloat);
    pub fn glUniformMatrix2x3fv(l: GLint, n: GLsizei, t: GLboolean, v: *const GLfloat);
    pub fn glUniformMatrix3x2fv(l: GLint, n: GLsizei, t: GLboolean, v: *const GLfloat);
    pub fn glUniformMatrix2x4fv(l: GLint, n: GLsizei, t: GLboolean, v: *const GLfloat);
    pub fn glUniformMatrix4x2fv(l: GLint, n: GLsizei, t: GLboolean, v: *const GLfloat);
    pub fn glUniformMatrix3x4fv(l: GLint, n: GLsizei, t: GLboolean, v: *const GLfloat);
    pub fn glUniformMatrix4x3fv(l: GLint, n: GLsizei, t: GLboolean, v: *const GLfloat);
    pub fn glUseProgram(p: GLuint);
    pub fn glValidateProgram(p: GLuint);
    pub fn glVertexAttrib4fv(i: GLuint, v: *const GLfloat);
    pub fn glVertexAttribI4iv(i: GLuint, v: *const GLint);
    pub fn glVertexAttribI4uiv(i: GLuint, v: *const GLuint);
    pub fn glVertexAttribPointer(i: GLuint, size: GLint, ty: GLenum, norm: GLboolean, stride: GLsizei, offset: *const c_void);
    pub fn glVertexAttribIPointer(i: GLuint, size: GLint, ty: GLenum, stride: GLsizei, offset: *const c_void);
    pub fn glVertexAttribDivisor(i: GLuint, d: GLuint);
    pub fn glViewport(x: GLint, y: GLint, w: GLsizei, h: GLsizei);
    pub fn glReadBuffer(b: GLenum);
    pub fn glDrawBuffers(n: GLsizei, b: *const GLenum);
    pub fn glDrawRangeElements(mode: GLenum, start: GLuint, end: GLuint, count: GLsizei, ty: GLenum, offset: *const c_void);
    pub fn glDrawArraysInstanced(mode: GLenum, first: GLint, count: GLsizei, n: GLsizei);
    pub fn glDrawElementsInstanced(mode: GLenum, count: GLsizei, ty: GLenum, offset: *const c_void, n: GLsizei);
    pub fn glBlitFramebuffer(a: GLint, b: GLint, c: GLint, d: GLint, e: GLint, f: GLint, g: GLint, h: GLint, mask: GLbitfield, filter: GLenum);
    pub fn glFramebufferTextureLayer(t: GLenum, a: GLenum, tex: GLuint, l: GLint, layer: GLint);
    pub fn glInvalidateFramebuffer(t: GLenum, n: GLsizei, a: *const GLenum);
    pub fn glInvalidateSubFramebuffer(t: GLenum, n: GLsizei, a: *const GLenum, x: GLint, y: GLint, w: GLsizei, h: GLsizei);
    pub fn glGetInternalformativ(t: GLenum, f: GLenum, p: GLenum, size: GLsizei, out: *mut GLint);
    pub fn glCopyBufferSubData(r: GLenum, w: GLenum, ro: GLintptr, wo: GLintptr, size: GLsizeiptr);
    pub fn glMapBufferRange(t: GLenum, o: GLintptr, l: GLsizeiptr, access: GLbitfield) -> *mut c_void;
    pub fn glUnmapBuffer(t: GLenum) -> GLboolean;
    pub fn glGetFragDataLocation(p: GLuint, name: *const i8) -> GLint;
    pub fn glClearBufferfv(b: GLenum, d: GLint, v: *const GLfloat);
    pub fn glClearBufferiv(b: GLenum, d: GLint, v: *const GLint);
    pub fn glClearBufferuiv(b: GLenum, d: GLint, v: *const GLuint);
    pub fn glClearBufferfi(b: GLenum, d: GLint, depth: GLfloat, stencil: GLint);
    pub fn glGenQueries(n: GLsizei, out: *mut GLuint);
    pub fn glDeleteQueries(n: GLsizei, names: *const GLuint);
    pub fn glIsQuery(n: GLuint) -> GLboolean;
    pub fn glBeginQuery(t: GLenum, q: GLuint);
    pub fn glEndQuery(t: GLenum);
    pub fn glGetQueryiv(t: GLenum, p: GLenum, out: *mut GLint);
    pub fn glGetQueryObjectuiv(q: GLuint, p: GLenum, out: *mut GLuint);
    pub fn glGenSamplers(n: GLsizei, out: *mut GLuint);
    pub fn glDeleteSamplers(n: GLsizei, names: *const GLuint);
    pub fn glIsSampler(n: GLuint) -> GLboolean;
    pub fn glBindSampler(u: GLuint, s: GLuint);
    pub fn glSamplerParameteri(s: GLuint, p: GLenum, v: GLint);
    pub fn glSamplerParameterf(s: GLuint, p: GLenum, v: GLfloat);
    pub fn glGetSamplerParameteriv(s: GLuint, p: GLenum, out: *mut GLint);
    pub fn glGetSamplerParameterfv(s: GLuint, p: GLenum, out: *mut GLfloat);
    pub fn glFenceSync(c: GLenum, f: GLbitfield) -> GLsync;
    pub fn glIsSync(s: GLsync) -> GLboolean;
    pub fn glDeleteSync(s: GLsync);
    pub fn glClientWaitSync(s: GLsync, f: GLbitfield, t: GLuint64) -> GLenum;
    pub fn glWaitSync(s: GLsync, f: GLbitfield, t: GLuint64);
    pub fn glGetSynciv(s: GLsync, p: GLenum, size: GLsizei, len: *mut GLsizei, out: *mut GLint);
    pub fn glGenTransformFeedbacks(n: GLsizei, out: *mut GLuint);
    pub fn glDeleteTransformFeedbacks(n: GLsizei, names: *const GLuint);
    pub fn glIsTransformFeedback(n: GLuint) -> GLboolean;
    pub fn glBindTransformFeedback(t: GLenum, n: GLuint);
    pub fn glBeginTransformFeedback(mode: GLenum);
    pub fn glEndTransformFeedback();
    pub fn glPauseTransformFeedback();
    pub fn glResumeTransformFeedback();
    pub fn glTransformFeedbackVaryings(p: GLuint, n: GLsizei, names: *const *const i8, mode: GLenum);
    pub fn glGetTransformFeedbackVarying(p: GLuint, i: GLuint, bufsize: GLsizei, len: *mut GLsizei, size: *mut GLsizei, ty: *mut GLenum, name: *mut i8);
    pub fn glBindBufferBase(t: GLenum, i: GLuint, b: GLuint);
    pub fn glBindBufferRange(t: GLenum, i: GLuint, b: GLuint, o: GLintptr, s: GLsizeiptr);
    pub fn glGetUniformIndices(p: GLuint, n: GLsizei, names: *const *const i8, out: *mut GLuint);
    pub fn glGetActiveUniformsiv(p: GLuint, n: GLsizei, idx: *const GLuint, pname: GLenum, out: *mut GLint);
    pub fn glGetUniformBlockIndex(p: GLuint, name: *const i8) -> GLuint;
    pub fn glGetActiveUniformBlockiv(p: GLuint, i: GLuint, pname: GLenum, out: *mut GLint);
    pub fn glGetActiveUniformBlockName(p: GLuint, i: GLuint, size: GLsizei, len: *mut GLsizei, out: *mut i8);
    pub fn glUniformBlockBinding(p: GLuint, i: GLuint, b: GLuint);
    pub fn glEnablei(cap: GLenum, i: GLuint);
    pub fn glDisablei(cap: GLenum, i: GLuint);
    pub fn glBlendEquationi(i: GLuint, mode: GLenum);
    pub fn glBlendEquationSeparatei(i: GLuint, rgb: GLenum, alpha: GLenum);
    pub fn glBlendFunci(i: GLuint, s: GLenum, d: GLenum);
    pub fn glBlendFuncSeparatei(i: GLuint, sr: GLenum, dr: GLenum, sa: GLenum, da: GLenum);
    pub fn glColorMaski(i: GLuint, r: GLboolean, g: GLboolean, b: GLboolean, a: GLboolean);
    pub fn glGenVertexArrays(n: GLsizei, out: *mut GLuint);
    pub fn glDeleteVertexArrays(n: GLsizei, names: *const GLuint);
    pub fn glIsVertexArray(n: GLuint) -> GLboolean;
    pub fn glBindVertexArray(n: GLuint);
}
