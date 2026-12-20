// A single-use execution process. Only the supervisor owns the RPC socket.
#include <iostream>
#include <js/CompilationAndEvaluation.h>
#include <js/ContextOptions.h>
#include <js/Initialization.h>
#include <js/MemoryCallbacks.h>
#include <js/Promise.h>
#include <js/SourceText.h>
#include <js/Stack.h>
#include <jsapi.h>
#include <jsfriendapi.h>
#include <signal.h>
#include <string>
#include <sys/prctl.h>
#include <unistd.h>

static int rejected;
static void track(JSContext *, bool, JS::HandleObject,
                  JS::PromiseRejectionHandlingState s, void *) {
  rejected += s == JS::PromiseRejectionHandlingState::Unhandled ? 1 : -1;
}
static bool emit(JSContext *cx, unsigned argc, JS::Value *vp) {
  auto args = JS::CallArgsFromVp(argc, vp);
  JS::RootedString str(cx, args[0].toString());
  auto bytes = JS_EncodeStringToUTF8(cx, str);
  if (!bytes)
    return false;
  std::cout << bytes.get() << std::endl;
  args.rval().setUndefined();
  return true;
}
static bool settled(JSContext *cx, unsigned argc, JS::Value *vp) {
  auto args = JS::CallArgsFromVp(argc, vp);
  if (!args[0].isObject())
    return false;
  JS::RootedObject p(cx, &args[0].toObject());
  if (!JS::IsPromiseObject(p))
    return false;
  args.rval().setBoolean(JS::GetPromiseState(p) != JS::PromiseState::Pending);
  return true;
}
static const JSClass globalClass = {"Application", JSCLASS_GLOBAL_FLAGS,
                                    &JS::DefaultGlobalClassOps};
static bool execute(JSContext *cx) {
  JS::RealmOptions opts;
  opts.creationOptions()
      .setSharedMemoryAndAtomicsEnabled(false)
      .setDefineSharedArrayBufferConstructor(false);
  JS::RootedObject g(cx, JS_NewGlobalObject(cx, &globalClass, nullptr,
                                            JS::DontFireOnNewGlobalHook, opts));
  if (!g)
    return false;
  JSAutoRealm realm(cx, g);
  if (!JS::InitRealmStandardClasses(cx) ||
      !JS_DefineFunction(cx, g, "_emit", emit, 1, 0) ||
      !JS_DefineFunction(cx, g, "_settled", settled, 1, 0))
    return false;
  const char script[] =
#include "application.inc"
      ;
  JS::SourceText<mozilla::Utf8Unit> src;
  JS::RootedValue step(cx), result(cx), arg(cx);
  if (!src.init(cx, script, sizeof(script) - 1,
                JS::SourceOwnership::Borrowed) ||
      !JS::Evaluate(cx, JS::CompileOptions(cx), src, &step))
    return false;
  std::string line;
  while (std::getline(std::cin, line)) {
    JS::RootedString input(
        cx, JS_NewStringCopyUTF8N(cx, JS::UTF8Chars(line.data(), line.size())));
    if (!input)
      return false;
    arg.setString(input);
    if (!JS::Call(cx, JS::UndefinedHandleValue, step, JS::HandleValueArray(arg),
                  &result))
      return false;
    js::RunJobs(cx);
    if (!JS::Call(cx, JS::UndefinedHandleValue, step,
                  JS::HandleValueArray::empty(), &result))
      return false;
    if (result.isString()) {
      if (rejected)
        return false;
      JS::RootedString str(cx, result.toString());
      auto bytes = JS_EncodeStringToUTF8(cx, str);
      if (!bytes)
        return false;
      std::cout << bytes.get() << std::endl;
      return true;
    }
  }
  return false;
}
int main(int argc, char **argv) {
  if (argc != 3 || prctl(PR_SET_PDEATHSIG, SIGKILL) ||
      getppid() != atoi(argv[2]))
    return 2;
  if (!JS_Init())
    return 2;
  auto cx = JS_NewContext(atoi(argv[1]));
  if (!cx)
    return 2;
  // An exhausted process must never resume script or perform another call.
  JS::SetOutOfMemoryCallback(cx, [](JSContext *, void *) { _exit(2); }, nullptr);
  JS_SetNativeStackQuota(cx, 1024 * 1024);
  JS::ContextOptionsRef(cx).setWasm(false);
  if (!js::UseInternalJobQueues(cx) || !JS::InitSelfHostedCode(cx))
    return 2;
  JS::SetPromiseRejectionTrackerCallback(cx, track);
  bool ok = execute(cx);
  bool oom = JS_IsThrowingOutOfMemory(cx);
  JS_ClearPendingException(cx);
  JS_DestroyContext(cx);
  JS_ShutDown();
  return ok ? 0 : oom ? 2 : 1;
}
