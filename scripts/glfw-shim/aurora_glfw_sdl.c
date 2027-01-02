// Aurora 的 GLFW 窗口层后端：在上游 GLFW 3.5.1 的 `_GLFWplatform` 接缝上挂一个 SDL3 平台。
//
// 为什么是「上游 GLFW + 一个后端」而不是手写 160 个门面函数：
//   MC 26.2 及以前的窗口层是 `org.lwjgl:lwjgl-glfw`，Java 侧一定要 dlopen 到一颗 bionic 的 libglfw.so。
//   六份 lwjgl-glfw jar 的 `glfw*` 并集是 160 个，而 `org.lwjgl.glfw.GLFW` 在 `<clinit>` 里一次性解析
//   本代全部函数指针（3.3.1 是 117 个、3.4.1 是 125 个），少一个就是 `<clinit>` 抛。
//   上游 GLFW 3.5.1 关掉 X11/Wayland/Win32/Cocoa 只为 bionic 编出来就已经有其中 131 个（真编过，量过），
//   剩下 29 个在 aurora_glfw_stubs.c 里补。手写 160 个门面没有意义：事件队列、错误回调、视频模式挑选
//   这些逻辑全要重写一遍，还得重写出 LWJGL 认的那些边界行为。
//
// 为什么后端底下是 SDL3：
//   启动链在安卓上一律走 `SdlMinecraftActivity`（Rust 侧 `boot_on_sdl`），那颗 activity 已经把 SDL 的
//   视频子系统、渲染线程和 Android Surface 起好了；26.3+ 那一代 MC 用的就是 `lwjgl-sdl`。所以老世代的
//   glfwCreateWindow 落到同一个 SDL 上，窗口面和真机已经出过帧的那条路是同一块 Surface，
//   不需要第二套 Surface 交接（那是 libaurora_vk_surface 那条独立的路）。
//
// 上下文：SDL_GL_CreateContext 建的是系统 EGL 上的 ES 上下文。桌面 GL 那一层由 gl4es 顶（同档位的
//   另一半，见 scripts/gl4es-pack.sh），它的版本号吃环境变量 `LIBGL_VERSION`，所以我们这边不用骗人：
//   `_glfwRefreshContextAttribs` 走我们下发的 getProcAddress 拿到 gl4es 的 glGetString，读回来是
//   「3.2 gl4es wrapper …」，MC 要的 3.2 那道版本门自然过（context.c 里那条门是硬失败；报假的版本号
//   只会把后面每一次取址都带偏，所以宁可让 gl4es 自己报）。
//
// 明确还没做的（写在这儿，别照这份当已验能力）：
//   * Vulkan 三颗（getRequiredInstanceExtensions / getPhysicalDevicePresentationSupport /
//     createWindowSurface）沿用 null 后端的行为，等于「不支持」：SDL3 那颗 libSDL3.so 没导出
//     SDL_GetAndroidNativeWindow，拿不到 ANativeWindow 就交不出 VkSurfaceKHR。
//   * GLFW 自己的 EGL 路径整个没走（getEGLPlatform / getEGLNativeDisplay / getEGLNativeWindow 留 null），
//     所以 libglfw.so 不依赖 libEGL，上下文全部经 SDL。
//   * 光标四颗沿用 null（返回「有」但什么都不画）：安卓上没有系统光标可言。
//   * 真机一次画面都没有。这一档过的只是编译门 + 导出面门 + 未定义符号门，屏幕上没有东西。

#include "internal.h"

#include <SDL3/SDL.h>

#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define AURORA_MAX_WINDOWS 8

typedef struct
{
    _GLFWwindow*  window;
    SDL_Window*   sdl;
    SDL_GLContext context;
} AuroraWindow;

static AuroraWindow auroraWindows[AURORA_MAX_WINDOWS];
static SDL_EventType auroraEmptyEvent = 0;
static GLFWbool auroraVideoInit = GLFW_FALSE;

// 桌面 GL 的取址顺序：先 gl4es（`AURORA_GL_LIB` 指的那颗绝对路径），再 SDL 的当前上下文。
// 顺序反了不行：glTexImage2D 这类名字在系统 ES 库里也有一份，先问 ES 就永远拿不到翻译层。
static void*
resolveDesktopGL(void)
{
    static GLFWbool tried = GLFW_FALSE;
    static void* handle = NULL;

    if (!tried)
    {
        const char* path = getenv("AURORA_GL_LIB");
        tried = GLFW_TRUE;
        if (path && path[0] != '\0')
            handle = dlopen(path, RTLD_LAZY | RTLD_LOCAL);
    }

    return handle;
}

static AuroraWindow*
findWindow(const _GLFWwindow* window)
{
    int i;
    if (!window)
        return NULL;
    for (i = 0;  i < AURORA_MAX_WINDOWS;  i++)
    {
        if (auroraWindows[i].window == window)
            return &auroraWindows[i];
    }
    return NULL;
}

static AuroraWindow*
findWindowBySDL(SDL_WindowID id)
{
    int i;
    if (id == 0)
        return NULL;
    for (i = 0;  i < AURORA_MAX_WINDOWS;  i++)
    {
        if (auroraWindows[i].sdl != NULL &&
            SDL_GetWindowID(auroraWindows[i].sdl) == id)
        {
            return &auroraWindows[i];
        }
    }
    return NULL;
}

static AuroraWindow*
acquireSlot(_GLFWwindow* window)
{
    int i;
    for (i = 0;  i < AURORA_MAX_WINDOWS;  i++)
    {
        if (auroraWindows[i].window == NULL)
        {
            auroraWindows[i].window = window;
            return &auroraWindows[i];
        }
    }
    return NULL;
}

static void
releaseSlot(AuroraWindow* slot)
{
    if (slot)
    {
        slot->window = NULL;
        slot->sdl = NULL;
        slot->context = NULL;
    }
}

//////////////////////////////////////////////////////////////////////////
//////                  scancode / 修饰键 / 文本翻译                //////
//////////////////////////////////////////////////////////////////////////

// GLFW 的 null 后端自带一张 `GLFW_NULL_SC_*` 码表（1..120，不是 USB HID 码），_glfwInitNull 会把它填进
// _glfw.null.keycodes / scancodes。我们把 SDL 的 scancode 折进同一张表，getKeyScancode /
// getScancodeName 就能原样沿用 null 的实现，不用另写一份键名表。
// 下面 include 的那张表是从两份头文件机器配对生成的（120 个 null 码里只有 F25 在 SDL 侧没有对应名字），
// 生成过程见 scripts/glfw-pack.sh 的注释。
static int
sdlScancodeToNull(SDL_Scancode scancode)
{
    switch (scancode)
    {
#include "aurora_scancode_cases.h"
        default: break;
    }
    return 0;
}

static int
glfwKeyFromSDL(const SDL_KeyboardEvent* event)
{
    const int nullSc = sdlScancodeToNull(event->scancode);
    int key;

    if (nullSc >= GLFW_NULL_SC_FIRST && nullSc <= GLFW_NULL_SC_LAST)
    {
        key = _glfw.null.keycodes[nullSc];
        if (key > 0)
            return key;
    }

    // 虚拟键盘常常只给 keysym 不给物理码。SDL 3.4 里可打印字符的 keysym 就是它的 Unicode 码
    // （`SDLK_A` = 0x61、`SDLK_0` = 0x30、`SDLK_SPACE` = 0x20），GLFW 那批 `GLFW_KEY_*` 在同一截
    // 用的也是 ASCII 大写值，所以这一段是直译，不是猜。（小写别名 `SDLK_a` 在 3.4 已经被拆成
    // `SDLK_a_renamed_SDLK_A`，写了连编都编不过。）
    if (event->key >= SDLK_A && event->key <= SDLK_Z)
        return event->key - SDLK_A + GLFW_KEY_A;
    if (event->key >= SDLK_0 && event->key <= SDLK_9)
        return event->key;
    if (event->key >= SDLK_SPACE && event->key <= SDLK_SLASH)
        return event->key;

    return GLFW_KEY_UNKNOWN;
}

static int
glfwMods(SDL_Keymod mod)
{
    int mods = 0;

    if (mod & (SDL_KMOD_LSHIFT | SDL_KMOD_RSHIFT))
        mods |= GLFW_MOD_SHIFT;
    if (mod & (SDL_KMOD_LCTRL | SDL_KMOD_RCTRL))
        mods |= GLFW_MOD_CONTROL;
    if (mod & (SDL_KMOD_LALT | SDL_KMOD_RALT))
        mods |= GLFW_MOD_ALT;
    if (mod & (SDL_KMOD_LGUI | SDL_KMOD_RGUI))
        mods |= GLFW_MOD_SUPER;
    if (mod & SDL_KMOD_CAPS)
        mods |= GLFW_MOD_CAPS_LOCK;
    if (mod & SDL_KMOD_NUM)
        mods |= GLFW_MOD_NUM_LOCK;

    return mods;
}

// UTF-8 逐码点喂 glfwSetCharCallback：安卓软键盘的输入全走这条路（SDL 发的是文本，不是按键）。
static void
inputUtf8(_GLFWwindow* window, const char* text, int mods)
{
    const unsigned char* p = (const unsigned char*) text;

    if (!text)
        return;

    while (*p)
    {
        unsigned int cp;
        int extra, i;

        if (*p < 0x80) { cp = *p; extra = 0; }
        else if ((*p & 0xE0) == 0xC0) { cp = *p & 0x1Fu; extra = 1; }
        else if ((*p & 0xF0) == 0xE0) { cp = *p & 0x0Fu; extra = 2; }
        else if ((*p & 0xF8) == 0xF0) { cp = *p & 0x07u; extra = 3; }
        else { p++; continue; }

        for (i = 0;  i < extra;  i++)
        {
            if ((p[1 + i] & 0xC0) != 0x80)
            {
                cp = 0;
                break;
            }
            cp = (cp << 6) | (unsigned int) (p[1 + i] & 0x3F);
        }
        p += 1 + extra;

        if (cp >= 0x20 && cp != 0x7F)
            _glfwInputChar(window, cp, mods, GLFW_PRESS);
    }
}

//////////////////////////////////////////////////////////////////////////
//////                            上下文层                          //////
//////////////////////////////////////////////////////////////////////////

static void
makeContextCurrentAurora(_GLFWwindow* window)
{
    if (window)
    {
        const AuroraWindow* slot = findWindow(window);

        if (!slot)
        {
            _glfwInputError(GLFW_PLATFORM_ERROR,
                            "Aurora SDL: 这个窗口的 SDL 记录不见了，切不了上下文");
            return;
        }

        if (!SDL_GL_MakeCurrent(slot->sdl, slot->context))
        {
            _glfwInputError(GLFW_PLATFORM_ERROR,
                            "Aurora SDL: SDL_GL_MakeCurrent 失败: %s", SDL_GetError());
            return;
        }
    }
    else
    {
        if (!SDL_GL_MakeCurrent(NULL, NULL))
        {
            _glfwInputError(GLFW_PLATFORM_ERROR,
                            "Aurora SDL: 清当前上下文失败: %s", SDL_GetError());
            return;
        }
    }

    _glfwPlatformSetTls(&_glfw.contextSlot, window);
}

static void
swapBuffersAurora(_GLFWwindow* window)
{
    const AuroraWindow* slot = findWindow(window);

    if (window != _glfwPlatformGetTls(&_glfw.contextSlot))
    {
        _glfwInputError(GLFW_PLATFORM_ERROR,
                        "Aurora SDL: 换缓冲必须在上下文当前的那个线程上调");
        return;
    }
    if (!slot || !slot->sdl)
        return;

    // 藏起来的时候不换：安卓上这块 Surface 不在前台时 eglSwapBuffers 会一直占着不放。
    if (!window->null.visible)
        return;

    SDL_GL_SwapWindow(slot->sdl);
}

static void
swapIntervalAurora(int interval)
{
    SDL_GL_SetSwapInterval(interval < 1 ? 0 : interval);
}

// glfwExtensionSupported 已经把 glGetString(GL_EXTENSIONS) / glGetStringi 那条主线走完了，
// 这一颗只是「平台自己的扩展串」。我们没有自己的 EGL/GLX 串可给，照 null 说不支持。
static int
extensionSupportedAurora(const char* extension)
{
    (void) extension;
    return GLFW_FALSE;
}

static GLFWglproc
getProcAddressAurora(const char* procname)
{
    GLFWglproc proc;
    void* gl = resolveDesktopGL();

    if (gl)
    {
        proc = (GLFWglproc) dlsym(gl, procname);
        if (proc)
            return proc;
    }

    return (GLFWglproc) SDL_GL_GetProcAddress(procname);
}

static void
destroyContextAurora(_GLFWwindow* window)
{
    AuroraWindow* slot = findWindow(window);

    if (slot && slot->context)
    {
        SDL_GL_DestroyContext(slot->context);
        slot->context = NULL;
    }
}

//////////////////////////////////////////////////////////////////////////
//////                            显示器                            //////
//////////////////////////////////////////////////////////////////////////

static SDL_DisplayID
primaryDisplay(void)
{
    return SDL_GetPrimaryDisplay();
}

static void
currentModeOf(SDL_DisplayID display, GLFWvidmode* mode)
{
    const SDL_DisplayMode* sdl = display ? SDL_GetCurrentDisplayMode(display) : NULL;

    memset(mode, 0, sizeof(*mode));
    if (sdl)
    {
        mode->width = sdl->w;
        mode->height = sdl->h;
        if (sdl->refresh_rate_numerator > 0 && sdl->refresh_rate_denominator > 0)
        {
            mode->refreshRate = (int) (sdl->refresh_rate_numerator /
                                       sdl->refresh_rate_denominator);
        }
        else
            mode->refreshRate = (int) sdl->refresh_rate;
    }
    else
    {
        SDL_Rect bounds;

        if (display && SDL_GetDisplayBounds(display, &bounds))
        {
            mode->width = bounds.w;
            mode->height = bounds.h;
        }
        else
        {
            mode->width = 1920;
            mode->height = 1080;
        }
        mode->refreshRate = 60;
    }

    if (mode->width <= 0)
        mode->width = 1920;
    if (mode->height <= 0)
        mode->height = 1080;
    mode->redBits = 8;
    mode->greenBits = 8;
    mode->blueBits = 8;
}

static void _glfwShowWindowAuroraSdl(_GLFWwindow* window);
static void _glfwFocusWindowAuroraSdl(_GLFWwindow* window);
static GLFWbool _glfwGetVideoModeAuroraSdl(_GLFWmonitor* monitor, GLFWvidmode* mode);

//////////////////////////////////////////////////////////////////////////
//////                            窗口层                            //////
//////////////////////////////////////////////////////////////////////////

static GLFWbool
createNativeWindowAurora(_GLFWwindow* window,
                         const _GLFWwndconfig* wndconfig,
                         const _GLFWctxconfig* ctxconfig,
                         const _GLFWfbconfig* fbconfig)
{
    AuroraWindow* slot;
    SDL_WindowFlags flags = 0;
    SDL_Window* sdl;

    // SDL3 建出来的窗口默认就是可见的（`SDL_WINDOW_SHOWN` 这个旗子已经拆掉），所以只有「不要可见」
    // 才需要显式说一声。MC 那条路 always visible，这一支只是不让 hint 悄悄反掉。
    if (!wndconfig->visible)
        flags |= SDL_WINDOW_HIDDEN;
    if (wndconfig->resizable)
        flags |= SDL_WINDOW_RESIZABLE;
    if (ctxconfig->client != GLFW_NO_API)
        flags |= SDL_WINDOW_OPENGL;

    sdl = SDL_CreateWindow(window->title ? window->title : "Minecraft",
                           wndconfig->width, wndconfig->height, flags);
    if (!sdl)
    {
        _glfwInputError(GLFW_PLATFORM_ERROR,
                        "Aurora SDL: SDL_CreateWindow 失败: %s", SDL_GetError());
        return GLFW_FALSE;
    }

    slot = acquireSlot(window);
    if (!slot)
    {
        SDL_DestroyWindow(sdl);
        _glfwInputError(GLFW_PLATFORM_ERROR,
                        "Aurora SDL: 同时最多支持 %d 个窗口", AURORA_MAX_WINDOWS);
        return GLFW_FALSE;
    }
    slot->sdl = sdl;

    window->null.xpos = wndconfig->xpos;
    window->null.ypos = wndconfig->ypos;
    window->null.width = wndconfig->width;
    window->null.height = wndconfig->height;
    window->null.visible = wndconfig->visible;
    window->null.iconified = GLFW_FALSE;
    window->null.maximized = wndconfig->maximized;
    window->null.resizable = wndconfig->resizable;
    window->null.decorated = wndconfig->decorated;
    window->null.floating = wndconfig->floating;
    window->null.transparent = fbconfig->transparent;
    window->null.opacity = 1.f;

    // 3.5 的 `_GLFWwndconfig` 里没有 monitor 这一项——`glfwCreateWindowMonitor` 在 `_glfwCreateWindow`
    // 里就把 `window->monitor` 填好了，平台后端只认这个。全屏失败不当致命：MC 在安卓上按窗口面画，
    // 后续 resize 事件会把它拉回窗口模式，报一条错误就够（真机上这块 Surface 本来就没有「桌面全屏」）。
    if (window->monitor)
    {
        if (!SDL_SetWindowFullscreen(sdl, true))
        {
            _glfwInputError(GLFW_PLATFORM_ERROR,
                            "Aurora SDL: 全屏失败: %s", SDL_GetError());
        }
    }

    if (ctxconfig->client == GLFW_NO_API)
        return GLFW_TRUE;

    SDL_GL_SetAttribute(SDL_GL_DOUBLEBUFFER, fbconfig->doublebuffer ? 1 : 0);
    SDL_GL_SetAttribute(SDL_GL_RED_SIZE, fbconfig->redBits);
    SDL_GL_SetAttribute(SDL_GL_GREEN_SIZE, fbconfig->greenBits);
    SDL_GL_SetAttribute(SDL_GL_BLUE_SIZE, fbconfig->blueBits);
    SDL_GL_SetAttribute(SDL_GL_ALPHA_SIZE, fbconfig->alphaBits);
    SDL_GL_SetAttribute(SDL_GL_DEPTH_SIZE, fbconfig->depthBits);
    SDL_GL_SetAttribute(SDL_GL_STENCIL_SIZE, fbconfig->stencilBits);
    SDL_GL_SetAttribute(SDL_GL_ACCUM_RED_SIZE, fbconfig->accumRedBits);
    SDL_GL_SetAttribute(SDL_GL_ACCUM_GREEN_SIZE, fbconfig->accumGreenBits);
    SDL_GL_SetAttribute(SDL_GL_ACCUM_BLUE_SIZE, fbconfig->accumBlueBits);
    SDL_GL_SetAttribute(SDL_GL_ACCUM_ALPHA_SIZE, fbconfig->accumAlphaBits);

    if (ctxconfig->client == GLFW_OPENGL_API)
    {
        SDL_GL_SetAttribute(SDL_GL_CONTEXT_PROFILE_MASK,
                            ctxconfig->profile == GLFW_OPENGL_COMPAT_PROFILE ?
                            SDL_GL_CONTEXT_PROFILE_COMPATIBILITY :
                            SDL_GL_CONTEXT_PROFILE_CORE);
        if (ctxconfig->forward)
            SDL_GL_SetAttribute(SDL_GL_CONTEXT_FLAGS, SDL_GL_CONTEXT_FORWARD_COMPATIBLE_FLAG);
    }
    else if (ctxconfig->client == GLFW_OPENGL_ES_API)
    {
        SDL_GL_SetAttribute(SDL_GL_CONTEXT_PROFILE_MASK, SDL_GL_CONTEXT_PROFILE_ES);
    }

    if (ctxconfig->major > 0)
        SDL_GL_SetAttribute(SDL_GL_CONTEXT_MAJOR_VERSION, ctxconfig->major);
    if (ctxconfig->minor > 0)
        SDL_GL_SetAttribute(SDL_GL_CONTEXT_MINOR_VERSION, ctxconfig->minor);

    slot->context = SDL_GL_CreateContext(sdl);
    if (!slot->context && ctxconfig->client == GLFW_OPENGL_API)
    {
        char detail[512];
        const char* first = SDL_GetError();

        snprintf(detail, sizeof(detail), "%s", first ? first : "未知");

        // 安卓的 EGL 配置表里只有 ES：要桌面 GL 的 major/minor/profile 在这里是必失败项。
        // 退回去按 ES 建一次上下文，桌面 GL 的语义交给 gl4es（版本门吃它的 LIBGL_VERSION）。
        SDL_GL_SetAttribute(SDL_GL_CONTEXT_PROFILE_MASK, SDL_GL_CONTEXT_PROFILE_ES);
        SDL_GL_SetAttribute(SDL_GL_CONTEXT_MAJOR_VERSION, 3);
        SDL_GL_SetAttribute(SDL_GL_CONTEXT_MINOR_VERSION, 2);
        slot->context = SDL_GL_CreateContext(sdl);
        if (!slot->context)
        {
            const char* second = SDL_GetError();

            SDL_DestroyWindow(sdl);
            releaseSlot(slot);
            _glfwInputError(GLFW_VERSION_UNAVAILABLE,
                            "Aurora SDL: 建上下文失败（先按桌面 GL %d.%d 要，再按 ES 3.2 试）: %s；第二次: %s",
                            ctxconfig->major, ctxconfig->minor, detail,
                            second ? second : "未知");
            return GLFW_FALSE;
        }
    }
    else if (!slot->context)
    {
        const char* detail = SDL_GetError();

        SDL_DestroyWindow(sdl);
        releaseSlot(slot);
        _glfwInputError(GLFW_PLATFORM_ERROR,
                        "Aurora SDL: SDL_GL_CreateContext 失败: %s",
                        detail ? detail : "未知");
        return GLFW_FALSE;
    }

    window->context.makeCurrent = makeContextCurrentAurora;
    window->context.swapBuffers = swapBuffersAurora;
    window->context.swapInterval = swapIntervalAurora;
    window->context.extensionSupported = extensionSupportedAurora;
    window->context.getProcAddress = getProcAddressAurora;
    window->context.destroy = destroyContextAurora;

    if (!_glfwRefreshContextAttribs(window, ctxconfig))
    {
        // 刷不出属性：多半是那条硬版本门（请求 3.2、报回来更低）。错误码由 _glfwRefreshContextAttribs
        // 自己发过，这儿不重复报，免得界面里两条一样的话看不出是哪一步。
        return GLFW_FALSE;
    }

    return GLFW_TRUE;
}

static GLFWbool
_glfwCreateWindowAuroraSdl(_GLFWwindow* window,
                           const _GLFWwndconfig* wndconfig,
                           const _GLFWctxconfig* ctxconfig,
                           const _GLFWfbconfig* fbconfig)
{
    if (!createNativeWindowAurora(window, wndconfig, ctxconfig, fbconfig))
        return GLFW_FALSE;

    if (window->monitor)
    {
        _glfwInputMonitorWindow(window->monitor, window);
        _glfwShowWindowAuroraSdl(window);
        _glfwFocusWindowAuroraSdl(window);
        if (wndconfig->centerCursor)
            _glfwCenterCursorInContentArea(window);
    }
    else
    {
        if (wndconfig->visible)
        {
            _glfwShowWindowAuroraSdl(window);
            if (wndconfig->focused)
                _glfwFocusWindowAuroraSdl(window);
        }
    }

    return GLFW_TRUE;
}

static void
_glfwDestroyWindowAuroraSdl(_GLFWwindow* window)
{
    AuroraWindow* slot = findWindow(window);

    if (window->monitor)
    {
        _glfwInputMonitorWindow(window->monitor, NULL);
        _glfwInputWindowMonitor(window, NULL);
    }

    if (_glfw.null.focusedWindow == window)
        _glfw.null.focusedWindow = NULL;

    if (window->context.destroy)
        window->context.destroy(window);

    if (slot)
    {
        if (slot->sdl)
            SDL_DestroyWindow(slot->sdl);
        releaseSlot(slot);
    }
}

static void
_glfwSetWindowTitleAuroraSdl(_GLFWwindow* window, const char* title)
{
    const AuroraWindow* slot = findWindow(window);
    if (slot && slot->sdl)
        SDL_SetWindowTitle(slot->sdl, title);
}

static void
_glfwGetWindowSizeAuroraSdl(_GLFWwindow* window, int* width, int* height)
{
    const AuroraWindow* slot = findWindow(window);

    if (slot && slot->sdl)
    {
        int w = window->null.width, h = window->null.height;
        if (SDL_GetWindowSize(slot->sdl, &w, &h))
        {
            window->null.width = w;
            window->null.height = h;
        }
    }

    if (width)
        *width = window->null.width;
    if (height)
        *height = window->null.height;
}

static void
_glfwSetWindowSizeAuroraSdl(_GLFWwindow* window, int width, int height)
{
    const AuroraWindow* slot = findWindow(window);

    if (window->monitor)
        return;

    if (slot && slot->sdl)
    {
        if (!SDL_SetWindowSize(slot->sdl, width, height))
        {
            _glfwInputError(GLFW_PLATFORM_ERROR,
                            "Aurora SDL: SDL_SetWindowSize 失败: %s", SDL_GetError());
            return;
        }
    }

    if (window->null.width != width || window->null.height != height)
    {
        window->null.width = width;
        window->null.height = height;
        _glfwInputFramebufferSize(window, width, height);
        _glfwInputWindowDamage(window);
        _glfwInputWindowSize(window, width, height);
    }
}

static void
_glfwGetFramebufferSizeAuroraSdl(_GLFWwindow* window, int* width, int* height)
{
    const AuroraWindow* slot = findWindow(window);
    int w = window->null.width, h = window->null.height;

    if (slot && slot->sdl)
    {
        if (!SDL_GetWindowSizeInPixels(slot->sdl, &w, &h))
        {
            w = window->null.width;
            h = window->null.height;
        }
    }

    if (width)
        *width = w;
    if (height)
        *height = h;
}

static void
_glfwGetWindowContentScaleAuroraSdl(_GLFWwindow* window, float* xscale, float* yscale)
{
    const AuroraWindow* slot = findWindow(window);
    float scale = 1.f;

    if (slot && slot->sdl)
    {
        const float density = SDL_GetWindowPixelDensity(slot->sdl);
        if (density > 0.f)
            scale = density;
    }

    if (xscale)
        *xscale = scale;
    if (yscale)
        *yscale = scale;
}

static void
_glfwShowWindowAuroraSdl(_GLFWwindow* window)
{
    const AuroraWindow* slot = findWindow(window);

    if (slot && slot->sdl)
        SDL_ShowWindow(slot->sdl);

    window->null.visible = GLFW_TRUE;
}

static void
_glfwHideWindowAuroraSdl(_GLFWwindow* window)
{
    const AuroraWindow* slot = findWindow(window);

    if (slot && slot->sdl)
        SDL_HideWindow(slot->sdl);

    window->null.visible = GLFW_FALSE;
}

static void
_glfwFocusWindowAuroraSdl(_GLFWwindow* window)
{
    const AuroraWindow* slot = findWindow(window);

    if (slot && slot->sdl)
        SDL_RaiseWindow(slot->sdl);

    _glfw.null.focusedWindow = window;
    _glfwInputWindowFocus(window, GLFW_TRUE);
}

static GLFWbool
_glfwWindowFocusedAuroraSdl(_GLFWwindow* window)
{
    const AuroraWindow* slot = findWindow(window);

    if (slot && slot->sdl)
        return (SDL_GetWindowFlags(slot->sdl) & SDL_WINDOW_INPUT_FOCUS) ? GLFW_TRUE : GLFW_FALSE;

    return _glfw.null.focusedWindow == window;
}

static GLFWbool
_glfwWindowIconifiedAuroraSdl(_GLFWwindow* window)
{
    return window->null.iconified;
}

static GLFWbool
_glfwWindowVisibleAuroraSdl(_GLFWwindow* window)
{
    return window->null.visible;
}

static GLFWbool
_glfwWindowMaximizedAuroraSdl(_GLFWwindow* window)
{
    return window->null.maximized;
}

static void
_glfwGetMonitorPosAuroraSdl(_GLFWmonitor* monitor, int* xpos, int* ypos)
{
    SDL_Rect bounds;
    const SDL_DisplayID display = primaryDisplay();

    (void) monitor;

    if (display && SDL_GetDisplayBounds(display, &bounds))
    {
        if (xpos)
            *xpos = bounds.x;
        if (ypos)
            *ypos = bounds.y;
        return;
    }

    if (xpos)
        *xpos = 0;
    if (ypos)
        *ypos = 0;
}

static void
_glfwGetMonitorContentScaleAuroraSdl(_GLFWmonitor* monitor, float* xscale, float* yscale)
{
    float scale = 1.f;
    const SDL_DisplayID display = primaryDisplay();

    (void) monitor;
    if (display)
    {
        const float sdl = SDL_GetDisplayContentScale(display);
        if (sdl > 0.f)
            scale = sdl;
    }

    if (xscale)
        *xscale = scale;
    if (yscale)
        *yscale = scale;
}

static void
_glfwGetMonitorWorkareaAuroraSdl(_GLFWmonitor* monitor,
                                 int* xpos, int* ypos, int* width, int* height)
{
    SDL_Rect bounds;
    const SDL_DisplayID display = primaryDisplay();

    (void) monitor;

    if (!display || !SDL_GetDisplayUsableBounds(display, &bounds))
    {
        GLFWvidmode mode;
        currentModeOf(display, &mode);
        if (xpos)
            *xpos = 0;
        if (ypos)
            *ypos = 0;
        if (width)
            *width = mode.width;
        if (height)
            *height = mode.height;
        return;
    }

    if (xpos)
        *xpos = bounds.x;
    if (ypos)
        *ypos = bounds.y;
    if (width)
        *width = bounds.w;
    if (height)
        *height = bounds.h;
}

static GLFWvidmode*
_glfwGetVideoModesAuroraSdl(_GLFWmonitor* monitor, int* found)
{
    GLFWvidmode* modes;

    (void) monitor;
    *found = 0;

    modes = (GLFWvidmode*) _glfw_calloc(1, sizeof(GLFWvidmode));
    if (!modes)
    {
        _glfwInputError(GLFW_PLATFORM_ERROR, "Aurora SDL: 分配视频模式失败");
        return NULL;
    }

    currentModeOf(primaryDisplay(), modes);
    *found = 1;
    return modes;
}

static GLFWbool
_glfwGetVideoModeAuroraSdl(_GLFWmonitor* monitor, GLFWvidmode* mode)
{
    (void) monitor;
    currentModeOf(primaryDisplay(), mode);
    return GLFW_TRUE;
}

//////////////////////////////////////////////////////////////////////////
//////                            输入设备                          //////
//////////////////////////////////////////////////////////////////////////

static void
_glfwGetCursorPosAuroraSdl(_GLFWwindow* window, double* xpos, double* ypos)
{
    float x = 0.f, y = 0.f;
    const AuroraWindow* slot = findWindow(window);

    if (slot && slot->sdl)
        SDL_GetMouseState(&x, &y);
    else
    {
        x = (float) (_glfw.null.xcursor - window->null.xpos);
        y = (float) (_glfw.null.ycursor - window->null.ypos);
    }

    if (xpos)
        *xpos = x;
    if (ypos)
        *ypos = y;
}

static void
_glfwSetCursorPosAuroraSdl(_GLFWwindow* window, double x, double y)
{
    const AuroraWindow* slot = findWindow(window);

    _glfw.null.xcursor = window->null.xpos + (int) x;
    _glfw.null.ycursor = window->null.ypos + (int) y;

    if (slot && slot->sdl)
        SDL_WarpMouseInWindow(slot->sdl, (float) x, (float) y);
}

static void
_glfwSetCursorModeAuroraSdl(_GLFWwindow* window, int mode)
{
    const AuroraWindow* slot = findWindow(window);

    if (!slot || !slot->sdl)
        return;

    if (mode == GLFW_CURSOR_DISABLED)
    {
        // 相对模式才是判据（桌面那台机上也一样）：MC 抓住鼠标靠的是它，不是隐藏光标。
        SDL_SetWindowRelativeMouseMode(slot->sdl, true);
        SDL_ShowCursor();
    }
    else if (mode == GLFW_CURSOR_HIDDEN)
    {
        SDL_SetWindowRelativeMouseMode(slot->sdl, false);
        SDL_HideCursor();
    }
    else
    {
        SDL_SetWindowRelativeMouseMode(slot->sdl, false);
        SDL_ShowCursor();
    }
}

static void
_glfwSetRawMouseMotionAuroraSdl(_GLFWwindow* window, GLFWbool enabled)
{
    const AuroraWindow* slot = findWindow(window);

    if (slot && slot->sdl)
        SDL_SetWindowRelativeMouseMode(slot->sdl, enabled ? true : false);
}

static GLFWbool
_glfwRawMouseMotionSupportedAuroraSdl(void)
{
    return GLFW_TRUE;
}

static void
_glfwSetClipboardStringAuroraSdl(const char* string)
{
    char* copy;

    if (!SDL_SetClipboardText(string))
    {
        _glfwInputError(GLFW_PLATFORM_ERROR,
                        "Aurora SDL: 写剪贴板失败: %s", SDL_GetError());
        return;
    }

    // 顺带填 null 那份缓存：glfwGetClipboardString 的返回值要活到下一次调用，而
    // SDL_GetClipboardText 给的串必须交回 SDL_free，不能直接当 GLFW 的返回值发出去。
    copy = _glfw_strdup(string);
    _glfw_free(_glfw.null.clipboardString);
    _glfw.null.clipboardString = copy;
}

static const char*
_glfwGetClipboardStringAuroraSdl(void)
{
    char* text = SDL_GetClipboardText();
    char* copy;

    if (!text)
    {
        // 剪贴板服务不可用的设备上至少不丢自己复制过的那份。
        return _glfw.null.clipboardString;
    }

    copy = _glfw_strdup(text);
    SDL_free(text);
    _glfw_free(_glfw.null.clipboardString);
    _glfw.null.clipboardString = copy;

    return _glfw.null.clipboardString;
}

//////////////////////////////////////////////////////////////////////////
//////                            事件循环                          //////
//////////////////////////////////////////////////////////////////////////

static void
dispatchAuroraEvent(const SDL_Event* event)
{
    AuroraWindow* slot;
    _GLFWwindow* window;

    if (auroraEmptyEvent != 0 && event->type == auroraEmptyEvent)
        return;

    slot = findWindowBySDL(event->window.windowID);
    if (!slot || !slot->sdl)
        return;
    window = slot->window;

    switch (event->type)
    {
        case SDL_EVENT_KEY_DOWN:
        case SDL_EVENT_KEY_UP:
        {
            const int action = event->key.down ? GLFW_PRESS : GLFW_RELEASE;
            _glfwInputKey(window,
                          glfwKeyFromSDL(&event->key),
                          sdlScancodeToNull(event->key.scancode),
                          action,
                          glfwMods(event->key.mod));
            break;
        }

        case SDL_EVENT_TEXT_INPUT:
            inputUtf8(window, event->text.text, glfwMods(SDL_GetModState()));
            break;

        case SDL_EVENT_MOUSE_MOTION:
            _glfwInputCursorPos(window, event->motion.x, event->motion.y);
            break;

        case SDL_EVENT_MOUSE_BUTTON_DOWN:
        case SDL_EVENT_MOUSE_BUTTON_UP:
        {
            const int button = (int) event->button.button;

            if (button < 1 || button > 8)
                break;

            _glfwInputMouseClick(window,
                                 GLFW_MOUSE_BUTTON_1 + (button - 1),
                                 event->button.down ? GLFW_PRESS : GLFW_RELEASE,
                                 glfwMods(SDL_GetModState()));
            break;
        }

        case SDL_EVENT_MOUSE_WHEEL:
        {
            const float sign = (event->wheel.direction == SDL_MOUSEWHEEL_FLIPPED) ? -1.f : 1.f;
            _glfwInputScroll(window, sign * event->wheel.x, sign * event->wheel.y);
            break;
        }

        case SDL_EVENT_WINDOW_RESIZED:
        {
            const int width = event->window.data1;
            const int height = event->window.data2;

            if (width <= 0 || height <= 0)
                break;

            window->null.width = width;
            window->null.height = height;
            _glfwInputWindowSize(window, width, height);
            _glfwInputFramebufferSize(window, width, height);
            _glfwInputWindowDamage(window);
            break;
        }

        case SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED:
        {
            const int width = event->window.data1;
            const int height = event->window.data2;

            if (width <= 0 || height <= 0)
                break;

            _glfwInputFramebufferSize(window, width, height);
            _glfwInputWindowDamage(window);
            break;
        }

        case SDL_EVENT_WINDOW_DISPLAY_SCALE_CHANGED:
        {
            float scale = 1.f;
            const float density = SDL_GetWindowPixelDensity(slot->sdl);
            if (density > 0.f)
                scale = density;
            _glfwInputWindowContentScale(window, scale, scale);
            break;
        }

        case SDL_EVENT_WINDOW_FOCUS_GAINED:
        case SDL_EVENT_WINDOW_FOCUS_LOST:
        {
            const GLFWbool focused = (event->type == SDL_EVENT_WINDOW_FOCUS_GAINED);
            if (focused)
                _glfw.null.focusedWindow = window;
            else if (_glfw.null.focusedWindow == window)
                _glfw.null.focusedWindow = NULL;
            _glfwInputWindowFocus(window, focused);
            break;
        }

        case SDL_EVENT_WINDOW_MINIMIZED:
            window->null.iconified = GLFW_TRUE;
            _glfwInputWindowIconify(window, GLFW_TRUE);
            break;

        case SDL_EVENT_WINDOW_RESTORED:
            window->null.iconified = GLFW_FALSE;
            _glfwInputWindowIconify(window, GLFW_FALSE);
            break;

        case SDL_EVENT_WINDOW_MAXIMIZED:
            window->null.maximized = GLFW_TRUE;
            _glfwInputWindowMaximize(window, GLFW_TRUE);
            break;

        case SDL_EVENT_WINDOW_CLOSE_REQUESTED:
            _glfwInputWindowCloseRequest(window);
            break;

        case SDL_EVENT_DROP_TEXT:
        {
            const char* text = event->drop.data;
            if (text)
                _glfwInputDrop(window, 1, &text);
            break;
        }

        default:
            break;
    }
}

static void
pumpAuroraEvents(void)
{
    SDL_Event event;

    while (SDL_PollEvent(&event))
        dispatchAuroraEvent(&event);
}

static void
_glfwPollEventsAuroraSdl(void)
{
    pumpAuroraEvents();
}

static void
_glfwWaitEventsAuroraSdl(void)
{
    SDL_Event event;

    if (SDL_WaitEvent(&event))
    {
        dispatchAuroraEvent(&event);
        pumpAuroraEvents();
    }
}

static void
_glfwWaitEventsTimeoutAuroraSdl(double timeout)
{
    SDL_Event event;

    if (timeout == 0.)
    {
        pumpAuroraEvents();
        return;
    }
    if (timeout < 0.)
    {
        _glfwWaitEventsAuroraSdl();
        return;
    }

    if (SDL_WaitEventTimeout(&event, (Sint32) (timeout * 1000.)))
    {
        dispatchAuroraEvent(&event);
        pumpAuroraEvents();
    }
}

static void
_glfwPostEmptyEventAuroraSdl(void)
{
    SDL_Event event;

    SDL_zero(event);
    event.type = auroraEmptyEvent;
    if (!SDL_PushEvent(&event))
    {
        _glfwInputError(GLFW_PLATFORM_ERROR,
                        "Aurora SDL: 推空事件失败: %s", SDL_GetError());
    }
}

//////////////////////////////////////////////////////////////////////////
//////                        后端生命周期与注册                    //////
//////////////////////////////////////////////////////////////////////////

static int
_glfwInitAuroraSdl(void)
{
    if (!_glfwInitNull())
        return GLFW_FALSE;

    if (!SDL_InitSubSystem(SDL_INIT_VIDEO))
    {
        const char* detail = SDL_GetError();
        _glfwTerminateNull();
        _glfwInputError(GLFW_PLATFORM_ERROR,
                        "Aurora SDL: SDL 视频子系统起不来（游戏不是跑在 SDL activity 上？）: %s",
                        detail ? detail : "未知");
        return GLFW_FALSE;
    }
    auroraVideoInit = GLFW_TRUE;

    auroraEmptyEvent = SDL_RegisterEvents(1);
    if (auroraEmptyEvent == ((SDL_EventType) -1))
    {
        const char* detail = SDL_GetError();
        SDL_QuitSubSystem(SDL_INIT_VIDEO);
        auroraVideoInit = GLFW_FALSE;
        _glfwTerminateNull();
        _glfwInputError(GLFW_PLATFORM_ERROR,
                        "Aurora SDL: 注册空事件失败: %s", detail ? detail : "未知");
        return GLFW_FALSE;
    }

    return GLFW_TRUE;
}

static void
_glfwTerminateAuroraSdl(void)
{
    int i;

    for (i = 0;  i < AURORA_MAX_WINDOWS;  i++)
    {
        AuroraWindow* slot = &auroraWindows[i];
        if (slot->sdl)
        {
            if (slot->context)
            {
                SDL_GL_DestroyContext(slot->context);
                slot->context = NULL;
            }
            SDL_DestroyWindow(slot->sdl);
            slot->sdl = NULL;
        }
        slot->window = NULL;
    }

    if (auroraVideoInit)
    {
        SDL_QuitSubSystem(SDL_INIT_VIDEO);
        auroraVideoInit = GLFW_FALSE;
    }
    auroraEmptyEvent = (SDL_EventType) 0;

    _glfwTerminateNull();
}

GLFWbool
_glfwConnectAuroraSdl(int platformID, _GLFWplatform* platform)
{
    // 先把 null 那份整个抄过来，再只盖住我们真做了事的那些槽位。留空不盖的那些——Vulkan 三颗、
    // EGL 三颗、光标四颗、手柄五颗、gamma 两颗、setWindowIcon/setWindowSizeLimits 之类——
    // 是 null 后端的「没有」，不是我们假装实现过；缺哪一条界面上就照 null 的行为回。
    if (!_glfwConnectNull(platformID, platform))
        return GLFW_FALSE;

    platform->platformID = GLFW_PLATFORM_NULL;
    platform->init = _glfwInitAuroraSdl;
    platform->terminate = _glfwTerminateAuroraSdl;

    platform->getCursorPos = _glfwGetCursorPosAuroraSdl;
    platform->setCursorPos = _glfwSetCursorPosAuroraSdl;
    platform->setCursorMode = _glfwSetCursorModeAuroraSdl;
    platform->setRawMouseMotion = _glfwSetRawMouseMotionAuroraSdl;
    platform->rawMouseMotionSupported = _glfwRawMouseMotionSupportedAuroraSdl;
    platform->setClipboardString = _glfwSetClipboardStringAuroraSdl;
    platform->getClipboardString = _glfwGetClipboardStringAuroraSdl;

    platform->getMonitorPos = _glfwGetMonitorPosAuroraSdl;
    platform->getMonitorContentScale = _glfwGetMonitorContentScaleAuroraSdl;
    platform->getMonitorWorkarea = _glfwGetMonitorWorkareaAuroraSdl;
    platform->getVideoModes = _glfwGetVideoModesAuroraSdl;
    platform->getVideoMode = _glfwGetVideoModeAuroraSdl;

    platform->createWindow = _glfwCreateWindowAuroraSdl;
    platform->destroyWindow = _glfwDestroyWindowAuroraSdl;
    platform->setWindowTitle = _glfwSetWindowTitleAuroraSdl;
    platform->getWindowSize = _glfwGetWindowSizeAuroraSdl;
    platform->setWindowSize = _glfwSetWindowSizeAuroraSdl;
    platform->getFramebufferSize = _glfwGetFramebufferSizeAuroraSdl;
    platform->getWindowContentScale = _glfwGetWindowContentScaleAuroraSdl;
    platform->showWindow = _glfwShowWindowAuroraSdl;
    platform->hideWindow = _glfwHideWindowAuroraSdl;
    platform->focusWindow = _glfwFocusWindowAuroraSdl;
    platform->windowFocused = _glfwWindowFocusedAuroraSdl;
    platform->windowIconified = _glfwWindowIconifiedAuroraSdl;
    platform->windowVisible = _glfwWindowVisibleAuroraSdl;
    platform->windowMaximized = _glfwWindowMaximizedAuroraSdl;

    platform->pollEvents = _glfwPollEventsAuroraSdl;
    platform->waitEvents = _glfwWaitEventsAuroraSdl;
    platform->waitEventsTimeout = _glfwWaitEventsTimeoutAuroraSdl;
    platform->postEmptyEvent = _glfwPostEmptyEventAuroraSdl;

    return GLFW_TRUE;
}
