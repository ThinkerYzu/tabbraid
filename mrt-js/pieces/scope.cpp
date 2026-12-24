// Runs a script on SpiderMonkey with Reflect.parse and prints its value: scope SCRIPT SOURCE, where the
// text of the file SOURCE is the script's global `source`. build.rs runs tools/pieces_scope.js in it.
#include <js/CompilationAndEvaluation.h>
#include <js/CompileOptions.h>
#include <js/Exception.h>
#include <js/Initialization.h>
#include <js/SourceText.h>
#include <jsapi.h>

#include <fstream>
#include <iostream>
#include <iterator>
#include <string>

static const JSClass globalClass = {"Scope", JSCLASS_GLOBAL_FLAGS, &JS::DefaultGlobalClassOps};

static std::string read(const char* path) {
  std::ifstream file(path, std::ios::binary);
  return {std::istreambuf_iterator<char>(file), {}};
}

static bool run(JSContext* cx, const char* path, const std::string& script, const std::string& source) {
  JS::RealmOptions options;
  JS::RootedObject global(cx, JS_NewGlobalObject(cx, &globalClass, nullptr, JS::DontFireOnNewGlobalHook, options));
  if (!global) return false;
  JSAutoRealm realm(cx, global);
  if (!JS::InitRealmStandardClasses(cx) || !JS_InitReflectParse(cx, global)) return false;
  JS::RootedString text(cx, JS_NewStringCopyUTF8N(cx, JS::UTF8Chars(source.data(), source.size())));
  JS::CompileOptions compile(cx);
  compile.setFileAndLine(path, 1);
  JS::SourceText<mozilla::Utf8Unit> code;
  JS::RootedValue value(cx);
  if (!text || !JS_DefineProperty(cx, global, "source", text, JSPROP_READONLY) ||
      !code.init(cx, script.data(), script.size(), JS::SourceOwnership::Borrowed) ||
      !JS::Evaluate(cx, compile, code, &value)) {
    JS::ExceptionStack error(cx);
    if (JS::StealPendingExceptionStack(cx, &error)) {
      JS::ErrorReportBuilder report(cx);
      if (report.init(cx, error, JS::ErrorReportBuilder::WithSideEffects)) JS::PrintError(stderr, report, false);
    }
    return false;
  }
  JS::RootedString result(cx, value.toString());
  JS::UniqueChars bytes = JS_EncodeStringToUTF8(cx, result);
  if (!bytes) return false;
  std::cout << bytes.get();
  return true;
}

int main(int argc, char** argv) {
  if (argc != 3 || !JS_Init()) return 2;
  JSContext* cx = JS_NewContext(256u << 20);
  if (!cx || !JS::InitSelfHostedCode(cx)) return 2;
  JS_SetNativeStackQuota(cx, 4 * 1024 * 1024);
  bool ok = run(cx, argv[1], read(argv[1]), read(argv[2]));
  JS_DestroyContext(cx);
  JS_ShutDown();
  return ok ? 0 : 1;
}
