// Drives Firefox's tokenizer and tree builder over a UTF-16 document and reports the tree to an MrtSink.
#include <algorithm>
#include <deque>
#include <memory>
#include <mutex>
#include "mrt_parser.h"
#include "nsHtml5AtomTable.h"
#include "nsHtml5AttributeName.h"
#include "nsHtml5ElementName.h"
#include "nsHtml5HtmlAttributes.h"
#include "nsHtml5NamedCharacters.h"
#include "nsHtml5Portability.h"
#include "nsHtml5StackNode.h"
#include "nsHtml5Tokenizer.h"
#include "nsHtml5TreeBuilder.h"
#include "nsHtml5UTF16Buffer.h"

namespace {
// The input buffer type has protected constructors; this exposes one.
class MrtBuffer : public nsHtml5UTF16Buffer {
 public:
  MrtBuffer(char16_t* aBuffer, int32_t aEnd) : nsHtml5UTF16Buffer(aBuffer, aEnd) {}
  ~MrtBuffer() {}
};
}  // namespace

// One piece of the parser's input: the document's text, or what one document.write wrote. The
// tokenizer edits the text in place, so it is a copy.
struct MrtChunk {
  std::unique_ptr<char16_t[]> text;
  std::unique_ptr<MrtBuffer> buffer;
};

struct MrtParser {
  nsHtml5AtomTable atoms;
  std::unique_ptr<nsHtml5TreeBuilder> builder;
  std::unique_ptr<nsHtml5Tokenizer> tokenizer;
  // the input not yet parsed, in order: a write inserts its text at the front (the insertion point is
  // just after the script that runs it, before the rest), as nsHtml5Parser::Parse puts the written
  // buffer before the remaining ones
  std::deque<MrtChunk> chunks;
  // whether the input is complete: the load's document from the start, a script-created parser's
  // once document.close() inserted the explicit EOF
  bool ended = true;
  bool lastWasCR = false;
  // after the end of the text: eof() called (it may pop a last script), then end()
  bool atEof = false;
  bool done = false;
};

// Called from any thread, any number of times; the first call does the work and every other call
// waits for it to finish (a plain `static bool done` let a second thread parse with half-built
// tables).
extern "C" void mrt_parser_init(void) {
  static std::once_flag once;
  std::call_once(once, [] {
  mrt_atomize(u"");  // builds the static atom table
  // The same list and order as nsHtml5Module::InitializeStatics() in Firefox.
  nsHtml5AttributeName::initializeStatics();
  nsHtml5ElementName::initializeStatics();
  nsHtml5HtmlAttributes::initializeStatics();
  nsHtml5NamedCharacters::initializeStatics();
  nsHtml5Portability::initializeStatics();
  nsHtml5StackNode::initializeStatics();
  nsHtml5Tokenizer::initializeStatics();
  nsHtml5TreeBuilder::initializeStatics();
  nsHtml5UTF16Buffer::initializeStatics();
  });
}

// A document, or (context_name non-null) a fragment parsed in the context of an element of that local
// name and namespace, as nsHtml5StringParser::ParseFragment does: the tree builder's fragment mode
// (setFragmentContext) picks the insertion mode and the tokenizer state from the context (RAWTEXT
// for <style>, RCDATA for <textarea>, table modes for table elements, ...). The fragment's nodes
// are the children of the root element the tree builder makes (Gecko gives it the DocumentFragment
// as context node instead).
// Put `len` units of text into what is left to parse, before its last `after` chunks (at the front when
// it has no more than those).
static void Insert(MrtParser* p, const char16_t* text, uint32_t len, size_t after = SIZE_MAX) {
  if (!len) return;
  MrtChunk chunk;
  chunk.text.reset(new char16_t[len + 1]);
  for (uint32_t i = 0; i < len; ++i) chunk.text[i] = text[i];
  chunk.text[len] = 0;
  chunk.buffer.reset(new MrtBuffer(chunk.text.get(), (int32_t)len));
  p->chunks.insert(p->chunks.end() - std::min(after, p->chunks.size()), std::move(chunk));
}

static MrtParser* Begin(const MrtSink* sink, const char16_t* text, uint32_t len, int declarative_shadow_roots,
                        int scripting_enabled, const char16_t* context_name, uint32_t context_len,
                        int32_t context_ns, int quirks) {
  auto* p = new MrtParser();
  p->builder.reset(new nsHtml5TreeBuilder(sink));
  p->tokenizer.reset(new nsHtml5Tokenizer(p->builder.get(), false));
  p->tokenizer->setInterner(&p->atoms);
  if (context_name) {
    p->builder->setFragmentContext(mrt_atomize(std::u16string_view(context_name, context_len)), context_ns, nullptr,
                                   quirks != 0);
  }
  // a document whose scripts run, and every fragment (nsHtml5StringParser::ParseFragment), parse
  // <noscript> as text; DOMParser and a page without script as elements
  p->builder->setScriptingEnabled(scripting_enabled != 0);
  p->builder->setIsSrcdocDocument(false);
  p->builder->setAllowDeclarativeShadowRoots(declarative_shadow_roots != 0);
  // a document whose scripts run reports its <script> elements' places (the tokenizer reads this in
  // start())
  p->builder->SetWantsLineAndColumn(!context_name && scripting_enabled != 0);
  p->tokenizer->start();

  Insert(p, text, len);
  return p;
}

// Tokenize until a <script> is popped (only when the builder suspends at scripts), until only the
// last `limit` chunks are left (a write parses its own text and what scripts in it write, not the
// rest: the insertion point's end), or until the document ends; returns the script, or 0.
static uint32_t Resume(MrtParser* p, size_t limit) {
  if (p->done) return 0;
  // As nsHtml5StringParser::Tokenize: the tokenizer returns after every carriage return (it reports
  // it as a line feed), and the caller drops a line feed that follows it and calls again. Called
  // once, the parse stopped at the first CR (session 35: Amazon, served with CRLF). It also returns
  // after a popped script (a suspension), with the buffer at the next character.
  while (!p->atEof && p->chunks.size() > limit) {
    MrtBuffer& buffer = *p->chunks.front().buffer;
    if (!buffer.hasMore()) {
      p->chunks.pop_front();
      continue;
    }
    buffer.adjust(p->lastWasCR);
    p->lastWasCR = false;
    if (buffer.hasMore()) {
      p->tokenizer->EnsureBufferSpace(buffer.getLength());
      p->lastWasCR = p->tokenizer->tokenizeBuffer(&buffer);
      if (uint32_t script = p->builder->TakePoppedScript()) return script;
    }
  }
  if (!p->atEof && (!p->ended || limit || !p->chunks.empty())) {
    // the end of what was written: its text goes into the tree now, as nsHtml5Parser::Parse's
    // Flush() of the tree builder after a write
    p->builder->flushCharacters();
    return 0;
  }
  if (!p->atEof) {
    p->atEof = true;
    // (the end of the file pops what is open, an unclosed <script> too, which runs as in Gecko)
    p->tokenizer->eof();
    if (uint32_t script = p->builder->TakePoppedScript()) return script;
  }
  p->tokenizer->end();
  p->done = true;
  return 0;
}

// The one-shot parse: every caller but a document whose scripts run at the parser's place.
static MrtParser* Parse(const MrtSink* sink, const char16_t* text, uint32_t len, int declarative_shadow_roots,
                        int scripting_enabled, const char16_t* context_name, uint32_t context_len,
                        int32_t context_ns, int quirks) {
  MrtParser* p = Begin(sink, text, len, declarative_shadow_roots, scripting_enabled, context_name, context_len,
                       context_ns, quirks);
  Resume(p, 0);
  return p;
}

extern "C" MrtParser* mrt_parse_document(const MrtSink* sink, const char16_t* text, uint32_t len,
                                         int declarative_shadow_roots, int scripting_enabled) {
  return Parse(sink, text, len, declarative_shadow_roots, scripting_enabled, nullptr, 0, 0, 0);
}

extern "C" MrtParser* mrt_parse_fragment(const MrtSink* sink, const char16_t* text, uint32_t len,
                                         int scripting_enabled, const char16_t* context_name,
                                         uint32_t context_len, int32_t context_ns, int quirks) {
  return Parse(sink, text, len, 0, scripting_enabled, context_name, context_len, context_ns, quirks);
}

extern "C" MrtParser* mrt_parser_begin_document(const MrtSink* sink, const char16_t* text, uint32_t len) {
  MrtParser* p = Begin(sink, text, len, 1, 1, nullptr, 0, 0, 0);
  p->builder->SetSuspendAtScripts(true);
  return p;
}

extern "C" MrtParser* mrt_parser_begin_script_created(const MrtSink* sink, int declarative_shadow_roots) {
  MrtParser* p = Begin(sink, u"", 0, declarative_shadow_roots, 1, nullptr, 0, 0, 0);
  p->builder->SetSuspendAtScripts(true);
  // (document.open sets the parser's "cannot change the mode flag": the document stays no-quirks
  // whatever doctype is written)
  p->builder->setForceNoQuirks(true);
  p->ended = false;
  return p;
}

extern "C" void mrt_parser_insert(MrtParser* p, const char16_t* text, uint32_t len, uint32_t after) {
  if (!p->atEof) Insert(p, text, len, after == UINT32_MAX ? SIZE_MAX : after);
}

extern "C" void mrt_parser_end(MrtParser* p) { p->ended = true; }

extern "C" uint32_t mrt_parser_chunks(MrtParser* p) { return (uint32_t)p->chunks.size(); }

extern "C" uint32_t mrt_parser_pending(MrtParser* p, uint32_t limit, char16_t* out) {
  uint32_t length = 0;
  for (size_t i = 0; i + limit < p->chunks.size(); ++i) {
    MrtBuffer& buffer = *p->chunks[i].buffer;
    const int32_t start = buffer.getStart(), end = buffer.getEnd();
    if (out) std::copy(buffer.getBuffer() + start, buffer.getBuffer() + end, out + length);
    length += end - start;
  }
  return length;
}

extern "C" int mrt_parser_done(MrtParser* p) { return p->done; }

extern "C" uint32_t mrt_parser_resume(MrtParser* p, void* ctx, uint32_t limit) {
  p->builder->SetSinkContext(ctx);
  return Resume(p, limit);
}

extern "C" void mrt_parser_free(MrtParser* p) { delete p; }
