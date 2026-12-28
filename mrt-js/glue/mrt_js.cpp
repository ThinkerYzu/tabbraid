// The C++ layer over the Firefox tree's SpiderMonkey: the context and global, the node reflectors
// with their wrapper cache, the DOM natives, and the memory report. Every DOM read or change goes
// to Rust through the mrt_dom_* callbacks (mrt_js.h); nothing of the DOM lives here.

#include <jsapi.h>
#include <jsfriendapi.h>
#include <js/Array.h>
#include <js/ArrayBuffer.h>
#include <js/CallAndConstruct.h>
#include <js/Equality.h>
#include <js/ForOfIterator.h>
#include <js/CharacterEncoding.h>
#include <js/CompilationAndEvaluation.h>
#include <js/Debug.h>
#include <js/Conversions.h>
#include <js/EnvironmentChain.h>
#include <js/ErrorReport.h>
#include <js/Exception.h>
#include <js/friend/ErrorMessages.h>
#include <js/friend/MicroTask.h>
#include <js/friend/WindowProxy.h>
#include <js/GCAPI.h>
#include <js/GCVector.h>
#include <js/Initialization.h>
#include <js/JSON.h>
#include <js/MapAndSet.h>
#include <js/MemoryMetrics.h>
#include <js/Modules.h>
#include <js/Principals.h>
#include <js/RealmIterators.h>
#include <js/Wrapper.h>
#include <js/Zone.h>
#include <js/Object.h>
#include <js/Promise.h>
#include <js/RegExp.h>
#include <js/RegExpFlags.h>
#include <js/ScriptPrivate.h>
#include <js/PropertyAndElement.h>
#include <js/PropertySpec.h>
#include <js/Proxy.h>
#include <js/shadow/Function.h>
#include <js/SourceText.h>
#include <js/StreamConsumer.h>
#include <js/StableStringChars.h>
#include <js/String.h>
#include <js/TracingAPI.h>
#include <js/UbiNode.h>
#include <js/UbiNodeBreadthFirst.h>
#include <js/experimental/TypedData.h>
#include <js/experimental/JSStencil.h>

#ifdef __APPLE__
#  include <malloc/malloc.h>
#else
#  include <malloc.h>
#endif
#include <algorithm>
#include <set>
#include <atomic>
#include <chrono>
#include <cmath>
#include <deque>
#include <cstdarg>
#include <cstdio>
#include <thread>
#include <cstring>
#include <ctime>
#include <pthread.h>
#include <memory>
#include <optional>
#include <map>
#include <mutex>
#include <condition_variable>
#include <strings.h>
#include <string>
#include <unordered_map>
#include <vector>
#include <unordered_set>

#include <brotli/decode.h>
#include <brotli/encode.h>
#include "zlib.h"

#include "mrt_js.h"
#ifdef MRT_HEAP_IMAGE
#include "js/experimental/HeapImage.h"
#endif
#include "html_interfaces.h"
#include "xpath/mrt_xpath.h"
#include "xpath/mrt_xslt.h"

// Prototype slots of the global, after the ones SpiderMonkey reserves (JSCLASS_GLOBAL_SLOT_COUNT),
// one per kind of reflector (Firefox has one prototype per WebIDL
// interface; the HTML element interfaces share one here, see DESIGN "Bindings").
enum ProtoSlot {
  SLOT_EVENT_TARGET = JSCLASS_GLOBAL_SLOT_COUNT,
  SLOT_WINDOW,
  SLOT_NODE,
  SLOT_ELEMENT,
  SLOT_HTML_ELEMENT,
  SLOT_SVG_ELEMENT,
  // SVG's <a> (SVGAElement.webidl), <svg> (SVGSVGElement.webidl, members not built) and their parent
  // interface; the other per-tag SVG interfaces are not built (GAPS B281): a <rect>
  // or a <g> is an SVGGraphicsElement
  SLOT_SVG_GRAPHICS_ELEMENT,
  SLOT_SVG_A_ELEMENT,
  SLOT_SVG_SVG_ELEMENT,
  SLOT_SVG_SCRIPT_ELEMENT,
  // <text>, <tspan> and <textPath> (SVGTextContentElement.webidl; B456)
  SLOT_SVG_TEXT_CONTENT_ELEMENT,
  SLOT_CHARACTER_DATA,
  SLOT_TEXT,
  SLOT_COMMENT,
  SLOT_DOCUMENT,
  SLOT_DOCUMENT_TYPE,
  SLOT_DOCUMENT_FRAGMENT,
  SLOT_SHADOW_ROOT,
  SLOT_CUSTOM_ELEMENT_REGISTRY,
  // interfaces with no nodes in an HTML document, there for scripts that patch their prototypes
  SLOT_CDATA_SECTION,
  SLOT_PROCESSING_INSTRUCTION,
  SLOT_XML_DOCUMENT,
  SLOT_HTML_DOCUMENT,
  SLOT_MUTATION_OBSERVER,
  SLOT_MUTATION_RECORD,
  // a worker's global (DESIGN, "Workers: the build plan"): WorkerGlobalScope's prototype, and its own
  // interface's, DedicatedWorkerGlobalScope or SharedWorkerGlobalScope
  SLOT_WORKER_GLOBAL_SCOPE,
  SLOT_WORKER_KIND_SCOPE,
  // one per HTML element interface below HTMLElement (html_interfaces.h)
  SLOT_HTML_INTERFACES,
  // not a prototype: bridge.js's hook for the legacy platform object reflectors (LegacyHook)
  SLOT_LEGACY_HOOK = SLOT_HTML_INTERFACES + HTML_INTERFACE_COUNT,
  // not a prototype: true once the window's bindings have loaded (__mrtBindingsLoaded): from then on
  // enumerating the global names every HTML element interface (Global_enumerate)
  SLOT_BINDINGS_LOADED,
  // not a prototype: the holder of the realm's RealmBindings record (native_interfaces.h)
  SLOT_NATIVE_BINDINGS,
  // not a prototype: window.event, the event a listener of this window's realm is handling
  // (native_dispatch.h)
  SLOT_CURRENT_EVENT,
  // not a prototype: the checkpoint baseline's bootstrap objects (task 15e1b, checkpointStore in
  // native_checkpoint.h), which no page code can reach
  SLOT_CHECKPOINT_BASELINE,
  // not a prototype: the built-in globals the window made after its checkpoint baseline, as made (task
  // b9d00, CheckpointMade in native_checkpoint.h)
  SLOT_CHECKPOINT_MADE,
  SLOT_COUNT
};

// Node kinds as mrt_dom::Kind numbers them.
enum NodeKind { KIND_DOCUMENT, KIND_ELEMENT, KIND_TEXT, KIND_COMMENT, KIND_DOCTYPE, KIND_FRAGMENT, KIND_SHADOW_ROOT };
// The marks in an arena node's flags (mrt_dom's TEXT_CDATA, COMMENT_PI, DOC_*): a text node that is a
// CDATASection, a comment node that is a ProcessingInstruction, a document's type, content type and
// interface.
enum NodeFlag { TEXT_CDATA = 1, COMMENT_PI = 1, DOC_XML = 1, DOC_CONTENT_TYPE = 14, DOC_XML_INTERFACE = 16, DOC_ABOUT_BLANK = 32 };
static const int32_t CT_HTML = 0, CT_XML = 2, CT_XHTML = 4, CT_SVG = 6;
// mrt_dom_link's `which`
enum NodeLink { LINK_PARENT, LINK_FIRST, LINK_LAST, LINK_NEXT, LINK_PREV, LINK_HOST, LINK_SHADOW_ROOT,
                LINK_SHADOW_INCLUDING_PARENT, LINK_ASSIGNED_SLOT, LINK_FLATTENED_PARENT };
// A shadow root's options, as mrt_dom's SR_* constants.
enum ShadowRootFlags { SR_CLOSED = 1, SR_CLONABLE = 2, SR_SERIALIZABLE = 4, SR_DELEGATES_FOCUS = 8, SR_MANUAL_SLOTS = 16,
                       SR_DECLARATIVE = 32, SR_FOR_INTERNALS = 64 };
static const int32_t NS_HTML = 3;
static const int32_t NS_SVG = 6;
static const int32_t NS_MATHML = 5;

// ---- custom elements: the data (dom/base/CustomElementRegistry.h) ----

// CustomElementData::State, kept in the arena node's flags (mrt_dom::CE_*).
enum CustomElementState { CE_UNCUSTOMIZED = 0, CE_UNDEFINED = 1, CE_FAILED = 2, CE_PRECUSTOMIZED = 3, CE_CUSTOM = 4 };

enum class ElementCallbackType {
  eConnected, eDisconnected, eAdopted, eAttributeChanged, eConnectedMove, eFormAssociated, eFormDisabled, eFormReset,
  eFormStateRestore
};

// LifecycleCallbackArgs: the attribute's name, old and new values (nullopt is null) for
// attributeChangedCallback; the namespace is always null (no namespaced attributes from script).
struct LifecycleCallbackArgs {
  std::string mName;
  std::optional<std::string> mOldValue, mNewValue;
  std::string mNamespace;  // "" for none (null in script)
  uint32_t mForm = 0;      // formAssociatedCallback's form, 0 for null
  bool mDisabled = false;  // formDisabledCallback's argument
  std::shared_ptr<JS::PersistentRootedValue> mState;  // formStateRestoreCallback's state
};

struct CustomElementDefinition {
  std::string mType;       // the name it was defined with
  std::string mLocalName;  // the same, or the tag a customized built-in element extends (B276)
  JS::Heap<JSObject*> mConstructor;
  // LifecycleCallbacks; null when the prototype has none
  JS::Heap<JSObject*> mConnectedCallback, mDisconnectedCallback, mAdoptedCallback, mAttributeChangedCallback,
      mConnectedMoveCallback;
  // FormAssociatedLifecycleCallbacks, read only when mFormAssociated
  JS::Heap<JSObject*> mFormAssociatedCallback, mFormDisabledCallback, mFormResetCallback, mFormStateRestoreCallback;
  std::vector<std::string> mObservedAttributes;
  bool mFormAssociated = false, mDisableInternals = false, mDisableShadow = false;
  // Elements being upgraded, innermost last; ALREADY_CONSTRUCTED_MARKER once its constructor ran.
  std::vector<uint32_t> mConstructionStack;

  bool IsInObservedAttributeList(const std::string& aName) const {
    for (const std::string& a : mObservedAttributes) {
      if (a == aName) return true;
    }
    return false;
  }
};
static const uint32_t ALREADY_CONSTRUCTED_MARKER = UINT32_MAX;
// (mrt-dom's forms.rs)
static const uint32_t FORM_VALUE_DIRTY = 1 << 0;
static const uint32_t FORM_CUSTOM_CONTROL = 1 << 10;
// What a control's kept state depends on besides its value (bridge.js KEYED_*): it was a password input
// (mHasBeenTypePassword), script changed its disabled attribute (mDisabledChanged), script set a hidden
// input's value (its mValueChanged)
static const uint32_t KEYED_WAS_PASSWORD = 1;
static const uint32_t KEYED_DISABLED_CHANGED = 2;
static const uint32_t KEYED_HIDDEN_SET = 4;
static const uint32_t KEYED_ALL = 7;

// One entry of an element's reaction queue: an upgrade, or a lifecycle callback with its arguments.
struct CustomElementReaction {
  CustomElementDefinition* mDefinition;  // the upgrade's definition; the callback's owner
  bool mIsUpgrade;
  ElementCallbackType mType;
  LifecycleCallbackArgs mArgs;
};

// One window's CustomElementRegistry (Gecko: nsGlobalWindowInner::mCustomElements): the names it
// defined, with their constructors from that window's script, and its whenDefined promises.
struct CustomElementRegistryData {
  uint32_t mDoc = 0;  // its window's document
  std::vector<std::unique_ptr<CustomElementDefinition>> mDefinitions;  // in definition order
  std::unordered_map<std::string, CustomElementDefinition*> mCustomDefinitions;
  std::unordered_map<std::string, JS::Heap<JSObject*>> mWhenDefinedPromiseMap;
  bool mIsCustomDefinitionRunning = false;
};

// The windows' CustomElementRegistries and the DocGroup's CustomElementReactionsStack (one stack
// for the page and its same-site frames, a registry for each window). Elements are node ids; the
// per-element CustomElementData lives in the two maps.
struct CustomElements {
  // by the document of the window that owns it (1 for the page's); kept when the window closes,
  // since its elements keep their definitions
  std::unordered_map<uint32_t, std::unique_ptr<CustomElementRegistryData>> mRegistries;
  // the definitions of all registries: 0 means no custom element exists and none can upgrade
  size_t mDefinitionCount = 0;
  // CustomElementData::mCustomElementDefinition and mReactionQueue
  std::unordered_map<uint32_t, CustomElementDefinition*> mElementDefinition;
  std::unordered_map<uint32_t, std::vector<CustomElementReaction>> mReactionQueue;
  // The form-associated custom elements that are custom (FORM_CUSTOM_CONTROL in the arena's form
  // state), by node id, each with the form owner and disabled state its callbacks were last told
  struct CustomControl {
    uint32_t mForm = 0;
    bool mDisabled = false;
    // what its state is kept under when the page's document is left, and found by when it is loaded
    // again (nsContentUtils::GenerateStateKey); empty for an element whose state is not kept
    std::string mStateKey;
  };
  std::map<uint32_t, CustomControl> mControls;
  // The undefined custom elements the parser put into a window's document, each with its number among
  // them: only the parser's elements get a state key (HTML_ELEMENT_INHIBIT_RESTORATION)
  std::unordered_map<uint32_t, uint32_t> mParserElements;
  // a document came back with its controls' states: bridge.js is asked for each control's
  bool mRestoresStates = false;
  // The browser's own controls (input, select, textarea, button) and the frame elements the parser put
  // into a window's document, by node id, with the key their state is kept under (AddStateKey)
  struct KeyedElement {
    uint32_t mDocument = 0;
    std::string mStateKey;
    uint32_t mFlags = 0;  // KEYED_*
  };
  std::map<uint32_t, KeyedElement> mKeyed;
  // Gecko's Document::GetNextControlNumber and GetNextFormNumber, and each form's controls so far
  struct StateKeyNumbers {
    uint32_t mControls = 0;
    uint32_t mFrames = 0;
    std::unordered_map<uint32_t, std::pair<uint32_t, uint32_t>> mForms;
  };
  StateKeyNumbers mPageNumbers;
  // the page's keyed elements whose state is to be given back at the parser's next stop
  std::vector<uint32_t> mToRestore;
  // CustomElementData::mType of the elements createElement(name, {is}) made, which have no `is`
  // attribute: their is value (IsValueOf; task 4881e)
  std::unordered_map<uint32_t, std::string> mIsValue;
  // CustomElementReactionsStack
  std::vector<std::vector<uint32_t>> mReactionsStack;
  std::vector<uint32_t> mBackupQueue;
  uint32_t mRecursionDepth = 0;
  bool mIsElementQueuePushedForCurrentRecursionDepth = false;
  bool mIsBackupQueueProcessing = false;
  // Set while a bridge.js method made of several DOM changes runs (__mrtCEReactions): the natives it
  // calls do not open reaction scopes of their own, as the steps of one Gecko method do not.
  bool mInCompoundMethod = false;
};

// ---- module scripts: the data (js/loader/LoadedScript.h, ModuleLoaderBase.h); the loader is below ----

// ScriptFetchInfo: what the private of a module record or of a classic script points at; here the base
// URL (the URL the script was fetched from, after redirects; the document's for an inline one), against
// which its imports resolve, and of its fetch options the CORS mode: whether it is
// CORS_USE_CREDENTIALS, that of the script element, which its imports take over.
//
// Counted, as Gecko's: the engine holds one reference for each script source it is the private of
// (HostAddRefScriptFetchInfo), and gives it to what eval and new Function compile in that script.
struct ScriptFetchInfo {
  ScriptFetchInfo() = default;
  ScriptFetchInfo(std::string aBaseURL, bool aWithCredentials)
      : mBaseURL(std::move(aBaseURL)), mWithCredentials(aWithCredentials) {}
  void AddRef() { mRefCount++; }
  void Release() {
    if (--mRefCount == 0) delete this;
  }

  std::string mBaseURL;
  bool mWithCredentials = false;
  // For the program in which a checkpoint's loader makes the functions of many scripts: the infos of
  // those scripts, by the lines of the program that hold their functions, and the program's file name.
  // Its own base URL is unused.
  struct Lines {
    uint32_t mFirst, mLast;
    RefPtr<ScriptFetchInfo> mInfo;
  };
  std::vector<Lines> mRestored;
  std::string mProgramName;

 private:
  uint32_t mRefCount = 0;
};

static void HostAddRefScriptFetchInfo(const JS::Value& aPrivate) {
  static_cast<ScriptFetchInfo*>(aPrivate.toPrivate())->AddRef();
}
static void HostReleaseScriptFetchInfo(const JS::Value& aPrivate) {
  static_cast<ScriptFetchInfo*>(aPrivate.toPrivate())->Release();
}

// ModuleScript (js/loader/LoadedScript.h): a compiled module, or the error compiling it gave.
struct ModuleScript {
  RefPtr<ScriptFetchInfo> mFetchInfo = new ScriptFetchInfo();
  JS::Heap<JSObject*> mModuleRecord;
  JS::Heap<JS::Value> mParseError;
  JS::Heap<JS::Value> mErrorToRethrow;
  // (task 1db3e) on a page opted in to checkpoints, its source text, which the checkpoint writer
  // reads its imports and exports from (the engine drops a module's script once it ran)
  JS::Heap<JSString*> mSource;
  bool HasParseError() const { return !mParseError.unbarrieredGet().isUndefined(); }
  bool HasErrorToRethrow() const { return !mErrorToRethrow.unbarrieredGet().isUndefined(); }
};

// The module map (mFetchedModules), keyed by type and URL as Gecko's ModuleMapKey. A module that did not
// load is not in it, so the next script or import() that names it fetches it again. Inline module
// scripts are not in it; their scripts are kept in `mInline` for
// as long as the page lives, as their records may be imported from (a cycle) or hold import.meta.
// A static import the engine asked for while a graph loads (HostLoadImportedModule), kept until
// LoadImportGroup loads it with the other imports of its module (task 79471).
struct PendingImport {
  JS::PersistentRootedScript mReferrer;
  JS::PersistentRootedObject mModuleRequest;
  JS::PersistentRootedValue mPayload;
  std::string mURI;
  JS::ModuleType mModuleType;
  bool mWithCredentials;
  PendingImport(JSContext* cx, JSScript* aReferrer, JSObject* aModuleRequest, const JS::Value& aPayload, std::string aURI,
                JS::ModuleType aType, bool aWithCredentials)
      : mReferrer(cx, aReferrer), mModuleRequest(cx, aModuleRequest), mPayload(cx, aPayload), mURI(std::move(aURI)),
        mModuleType(aType), mWithCredentials(aWithCredentials) {}
};

struct ModuleLoader {
  std::unordered_map<std::string, std::unique_ptr<ModuleScript>> mFetchedModules;
  // while a graph loads (FailedModulesScope): the keys of its modules that did not load, which its
  // other importers do not fetch again
  std::unordered_set<std::string> mFailedModules;
  std::vector<std::unique_ptr<ModuleScript>> mInline;
  // while StartFetchingModuleDependencies runs: the static imports asked for and not loaded yet
  std::vector<std::unique_ptr<PendingImport>> mPendingImports;
  int mLoadingGraphs = 0;
  // for the report: module fetches made, and those that failed
  size_t mFetches = 0, mFetchFailures = 0;
  // (task 1db3e) while a checkpoint's loader makes the saved modules again: no module is fetched,
  // and one asked for is noted, which fails the restore (an import of a module outside the image)
  bool mRestoring = false, mRestoreFetched = false;
};

// ---- mutation observers: the data (dom/base/nsDOMMutationObserver.h) ----
//
// Translated from Gecko with its names. A record holds node ids, not JS objects: arena nodes are
// never freed (GAPS B10), so an id stays valid, and the reflectors are made when the records are
// delivered. An attribute is named by its namespace ("" for none) and local name, as Gecko's
// (aNameSpaceID, aAttribute) pair.

struct nsDOMMutationObserver;

// nsDOMMutationRecord; the type is the record's `type` string. A void attribute name or old value
// is nullopt (null in script).
struct nsDOMMutationRecord {
  const char* mType = nullptr;  // "attributes", "characterData" or "childList"
  uint32_t mTarget = 0;
  std::optional<std::string> mAttrName;
  std::optional<std::string> mAttrNamespace;
  std::optional<std::string> mPrevValue;
  std::vector<uint32_t> mAddedNodes, mRemovedNodes;
  uint32_t mPreviousSibling = 0, mNextSibling = 0;
};

// nsMutationReceiverBase and nsMutationReceiver: one registration of an observer on a node, or a
// transient copy of one (`mParent`) put on a node removed from the observed subtree until the
// observer's next delivery. A transient receiver's options are its parent's.
struct nsMutationReceiver {
  nsDOMMutationObserver* mObserver = nullptr;  // null for a transient receiver
  nsMutationReceiver* mParent = nullptr;       // cleared after the microtask
  uint32_t mTarget = 0;                        // observe()'s target; 0 for a transient receiver
  uint32_t mRegisterTarget = 0;                // the node it is registered on
  std::vector<nsMutationReceiver*> mTransientReceivers;  // its clones (owned by the observer)
  std::vector<std::string> mAttributeFilter;
  bool mSubtree = false, mChildList = false, mCharacterData = false, mCharacterDataOldValue = false,
       mAttributes = false, mAllAttributes = false, mAttributeOldValue = false;

  nsDOMMutationObserver* Observer() { return mParent ? mParent->Observer() : mObserver; }
  uint32_t Target() { return mParent ? mParent->Target() : mTarget; }
  uint32_t RegisterTarget() { return mRegisterTarget; }
  nsMutationReceiver* GetParent() { return mParent; }
  bool Subtree() { return mParent ? mParent->Subtree() : mSubtree; }
  bool ChildList() { return mParent ? mParent->ChildList() : mChildList; }
  bool CharacterData() { return mParent ? mParent->CharacterData() : mCharacterData; }
  bool CharacterDataOldValue() { return mParent ? mParent->CharacterDataOldValue() : mCharacterDataOldValue; }
  bool Attributes() { return mParent ? mParent->Attributes() : mAttributes; }
  bool AllAttributes() { return mParent ? mParent->AllAttributes() : mAllAttributes; }
  bool AttributeOldValue() { return mParent ? mParent->AttributeOldValue() : mAttributeOldValue; }
  std::vector<std::string>& AttributeFilter() { return mParent ? mParent->AttributeFilter() : mAttributeFilter; }
};

// nsDOMMutationObserver. Its reflector holds it (reserved slot) and frees it when finalized; the
// reflector is kept alive while the observer observes a node or has records to deliver (Gecko:
// nsINode::BindObject and the scheduled list hold it).
struct nsDOMMutationObserver {
  JS::Heap<JSObject*> mReflector;
  JS::Heap<JSObject*> mCallback;
  std::vector<std::unique_ptr<nsMutationReceiver>> mReceivers;
  // the transient receivers by the node they are registered on
  std::vector<std::pair<uint32_t, std::vector<std::unique_ptr<nsMutationReceiver>>>> mTransientReceivers;
  std::vector<std::shared_ptr<nsDOMMutationRecord>> mCurrentMutations;  // one per mutation level
  std::vector<std::shared_ptr<nsDOMMutationRecord>> mPendingMutations;
  bool mWaitingForRun = false;
  uint64_t mId = 0;
  // whether something but its reflector holds it: it observes, or has records or transient
  // receivers until its next delivery
  bool Held() const {
    return !mReceivers.empty() || mWaitingForRun || !mPendingMutations.empty() || !mTransientReceivers.empty();
  }
};

class nsAutoMutationBatch;

// Gecko's statics (nsDOMMutationObserver's and nsAutoMutationBatch's), per context, and the nodes'
// observer lists (nsINode::GetMutationObservers).
struct MutationObservers {
  std::vector<std::unique_ptr<nsDOMMutationObserver>> mObservers;
  std::unordered_map<uint32_t, std::vector<nsMutationReceiver*>> mNodeObservers;
  // Document::MayHaveDOMMutationObservers: set by the first observe(), never cleared
  bool mMayHaveDOMMutationObservers = false;
  std::optional<std::vector<nsDOMMutationObserver*>> sScheduledMutationObservers;
  uint32_t sMutationLevel = 0;
  uint64_t sCount = 0;
  std::vector<std::vector<nsDOMMutationObserver*>> sCurrentlyHandlingObservers;
  nsAutoMutationBatch* sCurrentBatch = nullptr;
  // DocGroup::sPendingDocGroups: whether a microtask waits for the signal slot list
  bool sPendingSignalSlots = false;
};

// ---- sessionStorage (dom/storage/SessionStorage.cpp, SessionStorageCache.cpp) ----
//
// sessionStorage is the tab's, so it is page state and lives here (SPEC decision 14), where
// localStorage, the origin's, is forwarded to Firefox. One SessionStorageCache per origin, as
// SessionStorageManager keeps them. Strings are UTF-16, as nsString, so that the quota counts what
// Gecko counts. Not translated: the write optimizer and the actor (the cache's copy in the parent
// process, for session restore; the runtime's save does that, DESIGN "Page state outside the
// arena"), the storage event (it goes to the other same-origin documents of the tab: there are none
// without frames). Keys are in insertion order; Gecko's nsTHashMap order is its hash table's (GAPS).
class SessionStorageCache {
 public:
  struct DataSet {
    // dom.storage.default_quota (5 * 1024 KB), LocalStorageManager::GetOriginQuota
    static constexpr int64_t kOriginQuota = 5 * 1024 * 1024;
    bool ProcessUsageDelta(int64_t aDelta) {
      // Check limit per this origin
      int64_t newOriginUsage = mOriginQuotaUsage + aDelta;
      if (aDelta > 0 && newOriginUsage > kOriginQuota) {
        return false;
      }
      // Update size in our data set
      mOriginQuotaUsage = newOriginUsage;
      return true;
    }
    int64_t mOriginQuotaUsage = 0;
    // mKeys: the items, and an index into them by key
    std::vector<std::pair<std::u16string, std::u16string>> mKeys;
    std::unordered_map<std::u16string, size_t> mIndex;
  };

  uint32_t Length() const { return mDataSet.mKeys.size(); }
  // aResult is null (false) past the end
  bool Key(uint32_t aIndex, std::u16string& aResult) const {
    if (aIndex >= mDataSet.mKeys.size()) return false;
    aResult = mDataSet.mKeys[aIndex].first;
    return true;
  }
  bool GetItem(const std::u16string& aKey, std::u16string& aResult) const {
    auto it = mDataSet.mIndex.find(aKey);
    if (it == mDataSet.mIndex.end()) return false;
    aResult = mDataSet.mKeys[it->second].second;
    return true;
  }
  // NS_ERROR_DOM_QUOTA_EXCEEDED_ERR is kQuotaExceeded, NS_SUCCESS_DOM_NO_OPERATION kNoOperation
  enum Result { kOk, kNoOperation, kQuotaExceeded };
  Result SetItem(const std::u16string& aKey, const std::u16string& aValue) {
    int64_t delta = 0;
    auto it = mDataSet.mIndex.find(aKey);
    const std::u16string* oldValue = it == mDataSet.mIndex.end() ? nullptr : &mDataSet.mKeys[it->second].second;
    if (!oldValue) {
      // We only consider key size if the key doesn't exist before.
      delta = static_cast<int64_t>(aKey.size());
    }
    delta += static_cast<int64_t>(aValue.size()) - static_cast<int64_t>(oldValue ? oldValue->size() : 0);
    if (oldValue && *oldValue == aValue) {
      return kNoOperation;
    }
    if (!mDataSet.ProcessUsageDelta(delta)) {
      return kQuotaExceeded;
    }
    if (oldValue) {
      mDataSet.mKeys[it->second].second = aValue;
    } else {
      mDataSet.mIndex.emplace(aKey, mDataSet.mKeys.size());
      mDataSet.mKeys.emplace_back(aKey, aValue);
    }
    return kOk;
  }
  Result RemoveItem(const std::u16string& aKey) {
    auto it = mDataSet.mIndex.find(aKey);
    if (it == mDataSet.mIndex.end()) {
      return kNoOperation;
    }
    size_t i = it->second;
    // Recalculate the cached data size
    mDataSet.ProcessUsageDelta(-(static_cast<int64_t>(mDataSet.mKeys[i].second.size()) + static_cast<int64_t>(aKey.size())));
    mDataSet.mIndex.erase(it);
    mDataSet.mKeys.erase(mDataSet.mKeys.begin() + i);
    for (size_t j = i; j < mDataSet.mKeys.size(); j++) mDataSet.mIndex[mDataSet.mKeys[j].first] = j;
    return kOk;
  }
  void Clear() {
    mDataSet.ProcessUsageDelta(-mDataSet.mOriginQuotaUsage);
    mDataSet.mKeys.clear();
    mDataSet.mIndex.clear();
  }
  int64_t GetOriginQuotaUsage() const { return mDataSet.mOriginQuotaUsage; }
  // Heap bytes, for the memory report: the strings' buffers and the two tables
  size_t SizeOfExcludingThis() const {
    size_t n = mDataSet.mKeys.capacity() * sizeof(mDataSet.mKeys[0]);
    for (auto& [k, v] : mDataSet.mKeys) n += (2 * k.capacity() + v.capacity()) * sizeof(char16_t);  // the key twice: in the index too
    return n + mDataSet.mIndex.bucket_count() * sizeof(void*) + mDataSet.mIndex.size() * 32;
  }

 private:
  DataSet mDataSet;
};

struct CheckpointFill;

struct MrtJs {
  void* host = nullptr;
  JSContext* cx = nullptr;
  std::unique_ptr<JS::PersistentRootedObject> global;
  // Globals made by mrt_js_new_frame_global (the zone and compartment rules for frames; frames
  // themselves are not run yet).
  std::vector<std::unique_ptr<JS::PersistentRootedObject>> frames;
  // Rejected promises nobody handled yet, as Gecko keeps them (CycleCollectedJSContext): `uncaught`
  // for the console report (mUncaughtRejections), `aboutToBeNotified` for the unhandledrejection
  // event (mAboutToBeNotifiedRejectedPromises), and the ids of those the event was fired for and
  // that are still unhandled (mPendingUnhandledRejections). A handled promise leaves a null slot.
  std::vector<std::unique_ptr<JS::PersistentRootedObject>> uncaught, aboutToBeNotified, rejectionHandled;
  std::vector<uint64_t> pendingUnhandled;
  // Batches waiting for their task (__mrtRejectionTask): the unhandledrejection events of one
  // checkpoint (Gecko's NotifyUnhandledRejections runnable) and rejectionhandled events
  // (AsyncEventDispatcher).
  std::deque<std::vector<std::unique_ptr<JS::PersistentRootedObject>>> notifyBatches, handledBatches;
  // The wrapper cache: node id to reflector, like nsWrapperCache::mWrapper in each Gecko node.
  // Weak unless `preserved` (see DESIGN "Reflectors and the wrapper cache").
  std::vector<JS::Heap<JSObject*>> cache;
  std::vector<uint8_t> preserved;
  size_t errors = 0;
  // HTML's "performing a microtask checkpoint" flag: set while MicrotaskCheckpoint runs the jobs, so
  // that a listener called from one of them (at callback depth 0) does not start another.
  bool performingCheckpoint = false;
  // Page code on the stack that the runtime called (CycleCollectedJSContext::mMicroTaskLevel): a
  // source Rust evaluates other than the runtime's own `driver` and `worker` calls, and each callback
  // the glue calls between __mrtEnterCallback and __mrtLeaveCallback. Shared by the page's windows.
  uint32_t callbackDepth = 0;
  // The slow-script limit (SlowScriptInterrupt): when the task now running began, in steady-clock
  // nanoseconds and moved on by the time the task waited outside script (0: no task runs; the
  // watchdog thread reads it), and whether a script was just ended by it and is still unwinding.
  std::atomic<int64_t> taskStart{0};
  bool scriptStopped = false;
  // The windows whose page code no longer runs, because a script of theirs was stopped (BlockScripts);
  // `jobsPaused`: that happened since RunMicrotasks last looked, and the engine's job loop is paused.
  std::vector<std::unique_ptr<JS::PersistentRootedObject>> blockedGlobals;
  bool jobsPaused = false;
  // a worker whose script was stopped: it runs nothing more and ends with its task (CloseStoppedWorker)
  bool workerStopped = false;
  // a worker that was terminated while a script of it waited (WorkerScope_giveTurn): no script runs any more
  bool workerEnded = false;
  CustomElements ce;
  // Slots whose assigned nodes changed, waiting for their slotchange event (SlotChangeMicroTask).
  std::vector<uint32_t> signalSlots;
  // The live ranges and node iterators of every window (DESIGN "Ranges and traversal"): each record
  // is owned by its Range or NodeIterator (native_ranges.h, native_traversal.h; their finalizers
  // delete it) and knows its index here.
  std::vector<struct LiveBoundary*> ranges;
  // The XPathResults of every window that are node iterators, each record owned by its XPathResult
  // (native_xpath.h): XPathResult's nsIMutationObserver (DESIGN "XPath").
  std::vector<struct XPathResultWatch*> xpathResults;
  ModuleLoader modules;
  MutationObservers mo;
  // HTML's post-connection steps of an insertion (native_nodes.h's WithInsertionSteps): the
  // next InsertInternal takes deferNextFrames and leaves its frames' windows to be made in tree
  // order with the inserted scripts (FrameInserted), or at FlushDeferredFrames
  bool deferNextFrames = false, deferringFrames = false;
  std::vector<uint32_t> deferredFrameRoots;
  // a frame was removed since FireFramesRemoved last ran
  bool framesRemoved = false;
  // sessionStorage by origin (SessionStorageManager's caches)
  std::map<std::string, SessionStorageCache> sessionStorage;
  // The windows of same-origin frames (DESIGN, "Same-origin frames: the build plan"): each frame
  // element's document and global, in the page's zone and compartment (SPEC decision 15). The page's
  // own window (document 1, `global`) is not in the list. A closed window stays, so its global stays
  // the one its nodes' reflectors were made in.
  struct FrameWindow {
    uint32_t doc;
    // the frame element, 0 for a root window (its embedder in another runtime)
    uint32_t frame;
    std::unique_ptr<JS::PersistentRootedObject> global;
    bool closed;
    // When its frame got a window (Gecko: when the child BrowsingContext was made and appended to
    // its parent WindowContext's children): window.frames lists a document's frames by it. A
    // navigation to another origin's window keeps the old window's number, as it keeps the
    // BrowsingContext; a frame removed and inserted again gets a new one.
    uint64_t creation;
    // (persistent checkpoints, task 5da5c) the document the window was made with (its initial
    // about:blank), and its bootstrap baseline: what checkpointWindowScript returned when the window
    // was made on a page opted in to checkpoints, before any page code ran in it
    uint32_t initialDoc = 0;
    std::string checkpointBaseline;
    // closed with its removed frame, but the last events of its document have not run (FireFramesRemoved):
    // its scripts still see it open, with its parent and top (B562)
    bool ending = false;
    bool Gone() const { return closed && !ending; }
  };
  std::vector<FrameWindow> windows;
  uint64_t windowsCreated = 0;
  // (task 5da5c) the checkpoint baseline script (src/checkpoint/baseline.js) a page opted in to
  // checkpoints runs in each window it makes (mrt_js_checkpoint_set_window_script); empty otherwise
  std::string checkpointWindowScript;
  // The JS half of the bindings, evaluated in every window (Page::with_global, Page::load_bridge).
  std::string preludeSource, bridgeSource;
  // Each compiled once for the frame windows (task dcb24: compiling both for every new <iframe> took
  // ~50 ms, and Google Images inserts one around its clicks), as Gecko shares its own scripts'
  // stencils between globals; dropped under memory pressure (mrt_js_drop_window_stencils) and by
  // mrt_js_shrink_gc.
  RefPtr<JS::Stencil> preludeStencil, bridgeStencil;
  // bridge.js's pieces (Global_mrtPiece), each compiled at its first use in any window, dropped with
  // the two above
  std::unordered_map<std::string, RefPtr<JS::Stencil>> pieceStencils;
  // a dedicated worker's context (mrt_js_new_worker), not a page's
  bool worker = false;
  // The nodes the document's parser put into the tree since its last stop (mrt_js_parser_inserted),
  // for the reactions that wait for the stop (mrt_js_parser_stopped).
  std::vector<uint32_t> parserInserted;
  // The DOMExceptions' states, by exception (native_interfaces.h), shared by the page's windows
  std::unique_ptr<JS::PersistentRootedObject> exceptionStates;
  // the events' isTrusted getters by interface prototype (native_events.h)
  std::unique_ptr<JS::PersistentRootedObject> eventTrustedGetters;
  // document reflector -> its DOMImplementation ([SameObject]; native_nodes.h), made on first use in
  // the page's realm, shared by its windows
  std::unique_ptr<JS::PersistentRootedObject> implementations;
  // The lists found again by node and key (native_lists.h): [SameObject] lists and getElementsBy*'s.
  // The key is the node id's four bytes and the list's key. Weak, as `cache` is, unless the page put
  // state on the list (preserved: traced). Holds node ids (the keys).
  struct ListEntry {
    JS::Heap<JSObject*> list;
    bool preserved = false;
  };
  std::unordered_map<std::string, ListEntry> lists;
  // document.write's state of each document while it has one (native_nodes.h): its parser's script
  // nesting level and ignore-destructive-writes counter, which bridge.js's script runner moves
  // (__mrtWriteParser ops 6 and 7), and the depth of nested writes; for each of those nested scripts its
  // insertion point, as how many pieces of the parser's input came after it when it started; and the
  // script the parser is blocked at (Gecko's pending parsing-blocking script), or 0. An entry is erased
  // when all are back at zero, so between tasks only a blocked parser has one; it holds node ids.
  struct WriteState {
    int32_t nesting = 0, ignore = 0, level = 0;
    std::vector<uint32_t> points;
    uint32_t blocked = 0;
  };
  std::unordered_map<uint32_t, WriteState> writeStates;
  // the symbol the targets' listener lists are kept under (native_listeners.h)
  std::unique_ptr<JS::PersistentRooted<JS::Symbol*>> listenersKey;
  // prelude.js's INCUMBENTS, the incumbents of the listeners being called (native_dispatch.h)
  std::unique_ptr<JS::PersistentRootedObject> incumbents;
  // (task 6284c) The checkpoint loader's value builder (mrt_js_graph_*): the values made so far
  // from the validated graph, which the next array or object takes from the top. Made on first use,
  // released by mrt_js_graph_end. graphFailed: an operation failed; the rest do nothing and
  // finish reports it.
  std::unique_ptr<JS::PersistentRooted<JS::GCVector<JS::Value, 0, js::SystemAllocPolicy>>> graphStack;
  bool graphFailed = false;
  // (task 6284c) the record checkpointNatives.fill is defining, while Rust calls mrt_js_fill_put;
  // the last shape names fill was given and their property keys, for the next object of that shape
  struct CheckpointFill* checkpointFill = nullptr;
  std::unique_ptr<JS::PersistentRootedObject> fillNames;
  std::unique_ptr<JS::PersistentRooted<JS::GCVector<jsid, 8, js::SystemAllocPolicy>>> fillIds;
};

// One context per thread, so the hooks that get no closure find it here.
static thread_local MrtJs* tJs = nullptr;

// The global of document `doc`'s window: the page's for document 1, a frame's for its document
// (closed or not: its nodes keep their reflectors' global), its document's for a template contents
// owner (Gecko gives the owner that document's script handling object), null for a document without
// a window (createHTMLDocument, DOMParser).
static JSObject* WindowGlobalForDoc(uint32_t doc) {
  if (doc == 1) return *tJs->global;
  for (auto& w : tJs->windows)
    if (w.doc == doc) return *w.global;
  if (uint32_t host = mrt_dom_template_owner_host(tJs->host, doc)) return WindowGlobalForDoc(host);
  return nullptr;
}
// The frame window whose global is `global`, or null (the page's, or not a window).
static MrtJs::FrameWindow* FrameWindowOf(JSObject* global) {
  for (auto& w : tJs->windows)
    if (*w.global == global) return &w;
  return nullptr;
}
static bool ViewOfWindow(JSContext* cx, JSObject* aTarget, JS::MutableHandleValue rval);
static bool SameOriginGlobals(JSObject* aFirst, JSObject* aSecond);

// JS::DefaultGlobalClassOps, with a resolve hook that also makes the HTML element interfaces on first use.
static bool Global_resolve(JSContext* cx, JS::HandleObject obj, JS::HandleId id, bool* resolvedp);
static bool Global_addProperty(JSContext* cx, JS::HandleObject obj, JS::HandleId id, JS::HandleValue v);
static void CheckpointMade(JSContext* cx, JS::HandleObject global, const std::vector<std::string>& names,
                           JS::HandleObject seedObject = nullptr);
static bool Global_mrtCheckpointMade(JSContext* cx, unsigned argc, JS::Value* vp);
static bool Global_mayResolve(const JSAtomState& names, jsid id, JSObject* maybeObj);
static bool Global_enumerate(JSContext* cx, JS::HandleObject obj, JS::MutableHandleIdVector properties, bool enumerableOnly);
static const JSClassOps kGlobalClassOps = {Global_addProperty, nullptr, nullptr, Global_enumerate, Global_resolve,
                                           Global_mayResolve, nullptr, nullptr, nullptr, JS_GlobalObjectTraceHook};
static const JSClass kGlobalClass = {"Window", JSCLASS_GLOBAL_FLAGS_WITH_SLOTS(SLOT_COUNT - JSCLASS_GLOBAL_SLOT_COUNT), &kGlobalClassOps};

// ---- a frame's WindowProxy (Gecko's nsOuterWindowProxy, GAPS B260) ----
//
// A frame window's global is seen by script only through its WindowProxy: its window, self,
// globalThis and `this` are it, and the C++ layer hands it out wherever it hands out the global
// (contentWindow, frames, a message's source), so a frame element's contentWindow is one object for
// the frame's lifetime, as Gecko's is. The page's own window has none: the runtime's top window is
// never navigated in place. A forwarding wrapper of the frame's global, except while the frame's
// document runs in another runtime (bridge.js's cross-origin proxy in reserved slot 0, __mrtWindows
// 16): then every other window's access goes to that proxy, as Gecko transplants a frame's
// WindowProxy into a RemoteWindowProxy, while the frame's local window (its initial about:blank,
// or the document it left) still reaches its own global.
static const JSClass kWindowProxyClass = PROXY_CLASS_DEF("Proxy", JSCLASS_HAS_RESERVED_SLOTS(1));

class FrameWindowProxy final : public js::Wrapper {
 public:
  constexpr FrameWindowProxy() : js::Wrapper(0) {}
  static const FrameWindowProxy singleton;

  // the frame's window in another runtime, unless the caller is the frame's local window itself
  static JSObject* Remote(JSContext* cx, JS::HandleObject proxy) {
    JS::Value v = js::GetProxyReservedSlot(proxy, 0);
    if (!v.isObject()) return nullptr;
    if (JS::GetCurrentRealmOrNull(cx) == JS::GetObjectRealmOrNull(js::ToWindowIfWindowProxy(proxy))) return nullptr;
    return &v.toObject();
  }

  bool getOwnPropertyDescriptor(JSContext* cx, JS::HandleObject proxy, JS::HandleId id,
                                JS::MutableHandle<mozilla::Maybe<JS::PropertyDescriptor>> desc) const override {
    JS::RootedObject remote(cx, Remote(cx, proxy));
    if (remote) return JS_GetOwnPropertyDescriptorById(cx, remote, id, desc);
    return js::Wrapper::getOwnPropertyDescriptor(cx, proxy, id, desc);
  }
  bool defineProperty(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::Handle<JS::PropertyDescriptor> desc,
                      JS::ObjectOpResult& result) const override {
    JS::RootedObject remote(cx, Remote(cx, proxy));
    if (remote) return JS_DefinePropertyById(cx, remote, id, desc, result);
    return js::Wrapper::defineProperty(cx, proxy, id, desc, result);
  }
  bool ownPropertyKeys(JSContext* cx, JS::HandleObject proxy, JS::MutableHandleIdVector props) const override {
    JS::RootedObject remote(cx, Remote(cx, proxy));
    if (remote) return js::GetPropertyKeys(cx, remote, JSITER_OWNONLY | JSITER_HIDDEN | JSITER_SYMBOLS, props);
    return js::Wrapper::ownPropertyKeys(cx, proxy, props);
  }
  bool delete_(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::ObjectOpResult& result) const override {
    JS::RootedObject remote(cx, Remote(cx, proxy));
    if (remote) return JS_DeletePropertyById(cx, remote, id, result);
    return js::Wrapper::delete_(cx, proxy, id, result);
  }
  bool enumerate(JSContext* cx, JS::HandleObject proxy, JS::MutableHandleIdVector props) const override {
    JS::RootedObject remote(cx, Remote(cx, proxy));
    if (remote) return js::GetPropertyKeys(cx, remote, 0, props);
    return js::Wrapper::enumerate(cx, proxy, props);
  }
  bool getPrototype(JSContext* cx, JS::HandleObject proxy, JS::MutableHandleObject protop) const override {
    JS::RootedObject remote(cx, Remote(cx, proxy));
    if (remote) return JS_GetPrototype(cx, remote, protop);
    return js::Wrapper::getPrototype(cx, proxy, protop);
  }
  bool setPrototype(JSContext* cx, JS::HandleObject proxy, JS::HandleObject proto, JS::ObjectOpResult& result) const override {
    JS::RootedObject remote(cx, Remote(cx, proxy));
    if (remote) return JS_SetPrototype(cx, remote, proto) && result.succeed();
    return js::Wrapper::setPrototype(cx, proxy, proto, result);
  }
  bool getPrototypeIfOrdinary(JSContext* cx, JS::HandleObject proxy, bool* isOrdinary,
                              JS::MutableHandleObject protop) const override {
    if (Remote(cx, proxy)) {
      *isOrdinary = false;
      return true;
    }
    return js::Wrapper::getPrototypeIfOrdinary(cx, proxy, isOrdinary, protop);
  }
  bool setImmutablePrototype(JSContext* cx, JS::HandleObject proxy, bool* succeeded) const override {
    if (Remote(cx, proxy)) {
      *succeeded = false;
      return true;
    }
    return js::Wrapper::setImmutablePrototype(cx, proxy, succeeded);
  }
  bool preventExtensions(JSContext* cx, JS::HandleObject proxy, JS::ObjectOpResult& result) const override {
    JS::RootedObject remote(cx, Remote(cx, proxy));
    if (remote) return JS_PreventExtensions(cx, remote, result);
    return js::Wrapper::preventExtensions(cx, proxy, result);
  }
  bool isExtensible(JSContext* cx, JS::HandleObject proxy, bool* extensible) const override {
    JS::RootedObject remote(cx, Remote(cx, proxy));
    if (remote) return JS_IsExtensible(cx, remote, extensible);
    return js::Wrapper::isExtensible(cx, proxy, extensible);
  }
  bool has(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, bool* bp) const override {
    JS::RootedObject remote(cx, Remote(cx, proxy));
    if (remote) return JS_HasPropertyById(cx, remote, id, bp);
    return js::Wrapper::has(cx, proxy, id, bp);
  }
  bool hasOwn(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, bool* bp) const override {
    JS::RootedObject remote(cx, Remote(cx, proxy));
    if (remote) return JS_HasOwnPropertyById(cx, remote, id, bp);
    return js::Wrapper::hasOwn(cx, proxy, id, bp);
  }
  bool get(JSContext* cx, JS::HandleObject proxy, JS::HandleValue receiver, JS::HandleId id,
           JS::MutableHandleValue vp) const override {
    JS::RootedObject remote(cx, Remote(cx, proxy));
    if (remote) {
      JS::RootedValue self(cx, JS::ObjectValue(*remote));
      return JS_ForwardGetPropertyTo(cx, remote, id, self, vp);
    }
    return js::Wrapper::get(cx, proxy, receiver, id, vp);
  }
  bool set(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::HandleValue v, JS::HandleValue receiver,
           JS::ObjectOpResult& result) const override {
    JS::RootedObject remote(cx, Remote(cx, proxy));
    if (remote) {
      JS::RootedValue self(cx, JS::ObjectValue(*remote));
      return JS_ForwardSetPropertyTo(cx, remote, id, v, self, result);
    }
    return js::Wrapper::set(cx, proxy, id, v, receiver, result);
  }
  bool getOwnEnumerablePropertyKeys(JSContext* cx, JS::HandleObject proxy, JS::MutableHandleIdVector props) const override {
    JS::RootedObject remote(cx, Remote(cx, proxy));
    if (remote) return js::GetPropertyKeys(cx, remote, JSITER_OWNONLY, props);
    return js::Wrapper::getOwnEnumerablePropertyKeys(cx, proxy, props);
  }
  bool nativeCall(JSContext* cx, JS::IsAcceptableThis test, JS::NativeImpl impl, const JS::CallArgs& args) const override {
    // (a Window method called on it: none of the frame's in another runtime is one)
    JS::RootedObject proxy(cx, &args.thisv().toObject());
    if (Remote(cx, proxy)) return js::BaseProxyHandler::nativeCall(cx, test, impl, args);
    return js::Wrapper::nativeCall(cx, test, impl, args);
  }
  bool getBuiltinClass(JSContext* cx, JS::HandleObject proxy, js::ESClass* cls) const override {
    if (Remote(cx, proxy)) {
      *cls = js::ESClass::Other;
      return true;
    }
    return js::Wrapper::getBuiltinClass(cx, proxy, cls);
  }
  const char* className(JSContext* cx, JS::HandleObject proxy) const override {
    return Remote(cx, proxy) ? "Object" : js::Wrapper::className(cx, proxy);
  }
};
const FrameWindowProxy FrameWindowProxy::singleton;

// A new frame window's WindowProxy (before any of its script runs: the global's `this` becomes it)
static bool CreateWindowProxy(JSContext* cx, JS::HandleObject aGlobal) {
  js::WrapperOptions options;
  options.setClass(&kWindowProxyClass);
  JS::RootedObject proxy(cx, js::Wrapper::New(cx, aGlobal, &FrameWindowProxy::singleton, options));
  if (!proxy) return false;
  js::SetWindowProxy(cx, aGlobal, proxy);
  return true;
}

// A property added to a reflector by script (an expando) would be lost if the reflector were
// collected and made again, so it preserves the wrapper, as Gecko's generated addProperty hooks do
// (CGAddPropertyHook calls PreserveWrapper).
static bool Reflector_addProperty(JSContext* cx, JS::HandleObject obj, JS::HandleId id, JS::HandleValue v) {
  int32_t node = JS::GetReservedSlot(obj, 0).toInt32();
  if (tJs && size_t(node) < tJs->preserved.size()) {
    tJs->preserved[node] = 1;
  }
  return true;
}

static const JSClassOps kReflectorOps = {Reflector_addProperty, nullptr, nullptr, nullptr, nullptr,
                                         nullptr, nullptr, nullptr, nullptr, nullptr};
static const JSClass kReflectorClass = {"Node", JSCLASS_HAS_RESERVED_SLOTS(1), &kReflectorOps};

// ---- GC hooks of the wrapper cache ----

static void TracePreserved(JSTracer* trc, void* data) {
  MrtJs* js = static_cast<MrtJs*>(data);
  for (size_t i = 0; i < js->cache.size(); i++) {
    if (js->preserved[i] && js->cache[i].unbarrieredGet()) {
      JS::TraceEdge(trc, &js->cache[i], "preserved wrapper");
    }
  }
  // the registries' definitions and promises (CustomElementRegistry::TraceDefinitions)
  for (auto& [doc, registry] : js->ce.mRegistries) {
    for (auto& def : registry->mDefinitions) {
      JS::TraceEdge(trc, &def->mConstructor, "custom element constructor");
      for (JS::Heap<JSObject*>* cb : {&def->mConnectedCallback, &def->mDisconnectedCallback, &def->mAdoptedCallback,
                                      &def->mAttributeChangedCallback, &def->mConnectedMoveCallback, &def->mFormAssociatedCallback,
                                      &def->mFormDisabledCallback, &def->mFormResetCallback, &def->mFormStateRestoreCallback}) {
        if (cb->unbarrieredGet()) JS::TraceEdge(trc, cb, "custom element callback");
      }
    }
    for (auto& [name, promise] : registry->mWhenDefinedPromiseMap) {
      JS::TraceEdge(trc, &promise, "custom element whenDefined promise");
    }
  }
  // the module map and the inline module scripts (ModuleScript is traced by the cycle collector)
  auto traceModule = [trc](ModuleScript* ms) {
    if (!ms) return;
    if (ms->mModuleRecord.unbarrieredGet()) JS::TraceEdge(trc, &ms->mModuleRecord, "module record");
    JS::TraceEdge(trc, &ms->mParseError, "module parse error");
    JS::TraceEdge(trc, &ms->mErrorToRethrow, "module error to rethrow");
    if (ms->mSource.unbarrieredGet()) JS::TraceEdge(trc, &ms->mSource, "module source");
  };
  for (auto& [key, ms] : js->modules.mFetchedModules) traceModule(ms.get());
  for (auto& ms : js->modules.mInline) traceModule(ms.get());
  // the mutation observers that observe or have records to deliver (Gecko: the observed nodes and
  // the scheduled list hold them)
  for (auto& o : js->mo.mObservers) {
    if (o->Held()) JS::TraceEdge(trc, &o->mReflector, "MutationObserver");
  }
  // the lists the page put state on (native_lists.h)
  for (auto& [key, e] : js->lists) {
    if (e.preserved && e.list.unbarrieredGet()) JS::TraceEdge(trc, &e.list, "preserved list");
  }
}

static void SweepCache(JSTracer* trc, void* data) {
  MrtJs* js = static_cast<MrtJs*>(data);
  for (size_t i = 0; i < js->cache.size(); i++) {
    if (!js->preserved[i] && js->cache[i].unbarrieredGet()) {
      JS_UpdateWeakPointerAfterGC(trc, &js->cache[i]);
    }
  }
  // an observer held by nothing but its reflector goes with it
  auto& observers = js->mo.mObservers;
  for (size_t i = 0; i < observers.size();) {
    nsDOMMutationObserver* o = observers[i].get();
    if (!o->Held() && !JS_UpdateWeakPointerAfterGC(trc, &o->mReflector)) {
      observers.erase(observers.begin() + i);
    } else {
      i++;
    }
  }
  // a list nobody holds goes, and its entry with it
  for (auto it = js->lists.begin(); it != js->lists.end();) {
    if (!it->second.preserved && !JS_UpdateWeakPointerAfterGC(trc, &it->second.list)) {
      it = js->lists.erase(it);
    } else {
      ++it;
    }
  }
}

// ---- strings ----

// Lone surrogates in the arena (GAPS B280): the arena holds UTF-8, which has no form for a UTF-16
// surrogate without its pair, so DOM data keeps one in a private form that is still valid UTF-8
// (Rust reads the arena as str): ESC (the noncharacter U+10FFFF) followed by U+10F000 plus the
// surrogate's offset from U+D800. A real U+10FFFF is ESC twice where an escape could follow it
// (before ESC, a lone surrogate or U+10F000 to U+10F7FF), else itself, so a selector naming it
// matches. mrt-dom's parser sink writes the same form (mrt_dom::push_private_form); B161's JSON
// lines (mrt-api/src/surrogates.rs) always double ESC, and read it back the same way.
static const char kPrivateEsc[] = "\xF4\x8F\xBF\xBF";
static const uint32_t kPrivateBase = 0x10F000;

static void AppendUTF8(std::string& out, uint32_t cp) {
  if (cp < 0x80) {
    out += char(cp);
  } else if (cp < 0x800) {
    out += char(0xC0 | (cp >> 6));
    out += char(0x80 | (cp & 0x3F));
  } else if (cp < 0x10000) {
    out += char(0xE0 | (cp >> 12));
    out += char(0x80 | ((cp >> 6) & 0x3F));
    out += char(0x80 | (cp & 0x3F));
  } else {
    out += char(0xF0 | (cp >> 18));
    out += char(0x80 | ((cp >> 12) & 0x3F));
    out += char(0x80 | ((cp >> 6) & 0x3F));
    out += char(0x80 | (cp & 0x3F));
  }
}

// A JS string from UTF-8 that may hold the private form: its escapes become the code units they
// stand for (a lone surrogate, or U+10FFFF), so every read of the arena gives the page back what it
// stored. An ESC followed by anything else stays as it is.
static bool NewString(JSContext* cx, const char* s, size_t len, JS::MutableHandleValue rval) {
  JSString* str;
  if (!memmem(s, len, kPrivateEsc, 4)) {
    str = JS_NewStringCopyUTF8N(cx, JS::UTF8Chars(s, len));
  } else {
    std::u16string u;
    u.reserve(len);
    auto next = [&](size_t& i) -> uint32_t {
      unsigned char c = s[i++];
      if (c < 0x80) return c;
      int extra = c >= 0xF0 ? 3 : c >= 0xE0 ? 2 : 1;
      uint32_t cp = c & (0x3F >> extra);
      while (extra-- && i < len) cp = (cp << 6) | (s[i++] & 0x3F);
      return cp;
    };
    auto push = [&](uint32_t cp) {
      if (cp < 0x10000) {
        u += char16_t(cp);
      } else {
        u += char16_t(0xD800 + ((cp - 0x10000) >> 10));
        u += char16_t(0xDC00 + ((cp - 0x10000) & 0x3FF));
      }
    };
    for (size_t i = 0; i < len;) {
      uint32_t cp = next(i);
      if (cp == 0x10FFFF && i < len) {
        size_t j = i;
        uint32_t n = next(j);
        if (n == 0x10FFFF) {
          push(n);
          i = j;
          continue;
        }
        if (n >= kPrivateBase && n < kPrivateBase + 0x800) {
          u += char16_t(0xD800 + (n - kPrivateBase));
          i = j;
          continue;
        }
      }
      push(cp);
    }
    str = JS_NewUCStringCopyN(cx, u.data(), u.size());
  }
  if (!str) return false;
  rval.setString(str);
  return true;
}

// A DOMString argument that the arena stores as DOM data (text, attribute values), as UTF-8 in the
// private form: a lone surrogate is kept (Gecko stores UTF-16), as is an embedded U+0000. Names,
// URLs, CSS text and selectors take ArgUTF8 instead, as Gecko converts those to UTF-8 with U+FFFD.
static bool ArgDOMString(JSContext* cx, JS::HandleValue v, std::string& out) {
  JS::RootedString str(cx, JS::ToString(cx, v));
  if (!str) return false;
  JSLinearString* linear = JS_EnsureLinearString(cx, str);
  if (!linear) return false;
  if (!JS::LinearStringHasLatin1Chars(linear)) {
    JS::AutoCheckCannotGC nogc;
    const char16_t* p = JS::GetTwoByteLinearStringChars(nogc, linear);
    size_t n = JS::GetLinearStringLength(linear);
    // only a surrogate (lone, or U+10FFFF's pair) needs the slow path
    bool special = false;
    for (size_t i = 0; i < n && !special; i++) special = p[i] >= 0xD800 && p[i] <= 0xDFFF;
    if (special) {
      out.clear();
      out.reserve(n * 3);
      for (size_t i = 0; i < n; i++) {
        uint32_t c = p[i];
        if (c >= 0xD800 && c <= 0xDBFF && i + 1 < n && p[i + 1] >= 0xDC00 && p[i + 1] <= 0xDFFF) {
          uint32_t cp = 0x10000 + ((c - 0xD800) << 10) + (p[++i] - 0xDC00);
          AppendUTF8(out, cp);
          // a real U+10FFFF is doubled only where an escape could follow it: before another
          // U+10FFFF, a lone surrogate or U+10F000 to U+10F7FF
          if (cp == 0x10FFFF && i + 1 < n) {
            char16_t a = p[i + 1], b = i + 2 < n ? p[i + 2] : 0;
            bool pair = a >= 0xD800 && a <= 0xDBFF && b >= 0xDC00 && b <= 0xDFFF;
            uint32_t next = pair ? 0x10000 + ((a - 0xD800) << 10) + (b - 0xDC00) : a;
            if ((!pair && a >= 0xD800 && a <= 0xDFFF) || next == 0x10FFFF || (next >= kPrivateBase && next < kPrivateBase + 0x800)) {
              AppendUTF8(out, cp);
            }
          }
        } else if (c >= 0xD800 && c <= 0xDFFF) {
          AppendUTF8(out, 0x10FFFF);
          AppendUTF8(out, kPrivateBase + (c - 0xD800));
        } else {
          AppendUTF8(out, c);
        }
      }
      return true;
    }
  }
  out.resize(JS::GetDeflatedUTF8StringLength(linear));
  out.resize(JS::DeflateStringToUTF8Buffer(linear, mozilla::Span<char>(out.data(), out.size())));
  return true;
}

// The argument as UTF-8, converted as the WebIDL DOMString conversion does (ToString).
// A DOMString argument as UTF-8, all of it: an embedded U+0000 is kept (a C string would end there).
// Lone surrogates become U+FFFD, as in Gecko's UTF-16 to UTF-8 conversions; DOM data the arena
// stores takes ArgDOMString.
static bool ArgUTF8(JSContext* cx, JS::HandleValue v, std::string& out) {
  JS::RootedString str(cx, JS::ToString(cx, v));
  if (!str) return false;
  JSLinearString* linear = JS_EnsureLinearString(cx, str);
  if (!linear) return false;
  out.resize(JS::GetDeflatedUTF8StringLength(linear));
  out.resize(JS::DeflateStringToUTF8Buffer(linear, mozilla::Span<char>(out.data(), out.size())));
  return true;
}

// ---- reflectors ----

// The prototype slot of an element's interface, by its tag as Gecko's NS_NewHTMLElement picks the
// class (nsHTMLTagList.inc): HTMLElement for the tags without one of their own and for custom
// element names, HTMLUnknownElement for any other unknown tag. SVG namespace reflectors inherit
// SVGElement (SVGElement.webidl), enabling namespace checks during Vue mounting; an element in no
// namespace or another one is an Element. An SVG <a> is an SVGAElement (task 2b4ea: SvelteKit's
// router tests `instanceof SVGAElement` on every link), an <svg> an SVGSVGElement (task 3caa0: TikTok's
// sprite store tests `instanceof SVGSVGElement` while its app starts, and the ReferenceError stopped
// the app); the other SVG-specific interfaces, SVGSVGElement's own members and MathMLElement (MathML
// elements get HTMLElement) remain unimplemented (GAPS B281).
static int ElementProtoSlot(uint32_t id) {
  static const std::unordered_map<std::string, int> tags = [] {
    std::unordered_map<std::string, int> m;
    for (const auto& t : kHTMLTags) m[t.tag] = t.interface;
    return m;
  }();
  static const int unknown = [] {
    for (int i = 0; i < HTML_INTERFACE_COUNT; i++) {
      if (!strcmp(kHTMLInterfaceNames[i], "HTMLUnknownElement")) return i;
    }
    return -1;
  }();
  const char* s;
  size_t len;
  const int32_t ns = mrt_dom_name(tJs->host, id, &s, &len);
  if (ns == NS_SVG) {
    if (len == 1 && s[0] == 'a') return SLOT_SVG_A_ELEMENT;
    if (len == 3 && !memcmp(s, "svg", 3)) return SLOT_SVG_SVG_ELEMENT;
    if (len == 6 && !memcmp(s, "script", 6)) return SLOT_SVG_SCRIPT_ELEMENT;
    static const std::unordered_map<std::string, int> graphics = {
        {"text", SLOT_SVG_TEXT_CONTENT_ELEMENT}, {"tspan", SLOT_SVG_TEXT_CONTENT_ELEMENT}, {"textPath", SLOT_SVG_TEXT_CONTENT_ELEMENT},
        {"g", SLOT_SVG_GRAPHICS_ELEMENT}, {"path", SLOT_SVG_GRAPHICS_ELEMENT}, {"rect", SLOT_SVG_GRAPHICS_ELEMENT},
        {"circle", SLOT_SVG_GRAPHICS_ELEMENT}, {"ellipse", SLOT_SVG_GRAPHICS_ELEMENT}, {"line", SLOT_SVG_GRAPHICS_ELEMENT},
        {"polyline", SLOT_SVG_GRAPHICS_ELEMENT}, {"polygon", SLOT_SVG_GRAPHICS_ELEMENT}, {"image", SLOT_SVG_GRAPHICS_ELEMENT},
        {"use", SLOT_SVG_GRAPHICS_ELEMENT}, {"defs", SLOT_SVG_GRAPHICS_ELEMENT}, {"switch", SLOT_SVG_GRAPHICS_ELEMENT},
        {"foreignObject", SLOT_SVG_GRAPHICS_ELEMENT}};
    auto found = graphics.find(std::string(s, len));
    return found != graphics.end() ? found->second : SLOT_SVG_ELEMENT;
  }
  if (ns == NS_MATHML) return SLOT_HTML_ELEMENT;
  // an element in any other namespace (or none) is an Element (NS_NewElement's generic element)
  if (ns != NS_HTML) return SLOT_ELEMENT;
  auto it = tags.find(std::string(s, len));
  int iface = it != tags.end() ? it->second : mrt_dom_is_custom_element_name(s, len) ? -1 : unknown;
  return iface < 0 ? SLOT_HTML_ELEMENT : SLOT_HTML_INTERFACES + iface;
}

static int ProtoSlotOf(uint32_t id) {
  switch (mrt_dom_kind(tJs->host, id)) {
    // an HTML document is an HTMLDocument, as Gecko's nsHTMLDocument (a parsed text/html document,
    // createHTMLDocument's, DOMParser's text/html); an XML one is a plain Document (new Document())
    // unless it has the XMLDocument interface
    case KIND_DOCUMENT: {
      const uint8_t flags = mrt_dom_node_flags(tJs->host, id);
      return flags & DOC_XML_INTERFACE ? SLOT_XML_DOCUMENT : flags & DOC_XML ? SLOT_DOCUMENT : SLOT_HTML_DOCUMENT;
    }
    case KIND_ELEMENT: return ElementProtoSlot(id);
    case KIND_TEXT: return mrt_dom_node_flags(tJs->host, id) & TEXT_CDATA ? SLOT_CDATA_SECTION : SLOT_TEXT;
    case KIND_COMMENT: return mrt_dom_node_flags(tJs->host, id) & COMMENT_PI ? SLOT_PROCESSING_INSTRUCTION : SLOT_COMMENT;
    case KIND_DOCTYPE: return SLOT_DOCUMENT_TYPE;
    case KIND_SHADOW_ROOT: return SLOT_SHADOW_ROOT;
    default: return SLOT_DOCUMENT_FRAGMENT;
  }
}

// ---- legacy platform object reflectors (Web IDL #es-legacy-platform-objects) ----
//
// The reflector of a <select> (an indexed getter and setter) or a <form> (an indexed getter, and a
// named getter under [LegacyOverrideBuiltIns, LegacyUnenumerableNamedProperties]) is a proxy, as
// Gecko's DOMProxyHandler makes them: its supported indices and names are its own properties, live,
// with Web IDL's [[GetOwnProperty]], [[DefineOwnProperty]], [[Set]] and [[Delete]]. A JS Proxy cannot
// be one: its invariants forbid a configurable:false define running the setter. The target is an
// ordinary object holding the expandos, with the element's prototype. Which indices and names are
// supported, and the setter, are bridge.js's (__mrtLegacyHook, kept in the global's SLOT_LEGACY_HOOK).
enum LegacyKind { LEGACY_SELECT = 1, LEGACY_FORM = 2 };
enum LegacyHookOp { HOOK_LENGTH, HOOK_ITEM, HOOK_SET_INDEXED, HOOK_NAMES, HOOK_NAMED_ITEM };
enum LegacySlot { LEGACY_SLOT_NODE, LEGACY_SLOT_KIND, LEGACY_SLOT_COUNT };
static const JSClass kLegacyReflectorClass = PROXY_CLASS_DEF("Node", JSCLASS_HAS_RESERVED_SLOTS(LEGACY_SLOT_COUNT));

static int LegacyKindOf(JSObject* proxy) { return js::GetProxyReservedSlot(proxy, LEGACY_SLOT_KIND).toInt32(); }

// Calls the hook: op on the proxy's element with key and value; false with an exception pending.
static bool CallLegacyHook(JSContext* cx, JS::HandleObject proxy, LegacyHookOp op, JS::HandleValue key, JS::HandleValue value,
                           JS::MutableHandleValue rval) {
  JS::Value hook = JS::GetReservedSlot(JS::GetNonCCWObjectGlobal(proxy), SLOT_LEGACY_HOOK);
  if (!hook.isObject()) {
    rval.setUndefined();
    return true;
  }
  JS::RootedValue fn(cx, hook);
  JS::RootedValueArray<4> argv(cx);
  argv[0].setInt32(op);
  argv[1].setObject(*proxy);
  argv[2].set(key);
  argv[3].set(value);
  return JS_CallFunctionValue(cx, nullptr, fn, argv, rval);
}

// The array index `id` names (Web IDL's "is an array index"), as *index; false when it is none.
static bool LegacyIndexOf(JS::HandleId id, uint32_t* index) {
  if (id.isInt()) {
    if (id.toInt() < 0) return false;
    *index = uint32_t(id.toInt());
    return true;
  }
  if (!id.isString()) return false;
  return js::StringIsArrayIndex(id.toLinearString(), index);
}

// Whether the running script is the runtime's own, not the page's
static bool CalledByRuntimeScript(JSContext* cx) {
  JS::AutoFilename file;
  return JS::DescribeScriptedCaller(&file, cx) && file.get() &&
         (strcmp(file.get(), "prelude.js") == 0 || strcmp(file.get(), "bridge.js") == 0);
}

class LegacyReflectorHandler : public js::ForwardingProxyHandler {
 public:
  static const char family;
  constexpr LegacyReflectorHandler() : js::ForwardingProxyHandler(&family) {}

  // The element's item at `index`, undefined when the index is not supported
  static bool Item(JSContext* cx, JS::HandleObject proxy, uint32_t index, JS::MutableHandleValue v) {
    JS::RootedValue key(cx, JS::NumberValue(index));
    return CallLegacyHook(cx, proxy, HOOK_ITEM, key, JS::UndefinedHandleValue, v);
  }
  // The form's named item `id` when the name is visible (supported and no expando shadows it:
  // [LegacyOverrideBuiltIns] skips the prototype chain), else undefined
  static bool Named(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::MutableHandleValue v) {
    v.setUndefined();
    if (LegacyKindOf(proxy) != LEGACY_FORM || !id.isString()) return true;
    JS::RootedObject target(cx, js::GetProxyTargetObject(proxy));
    bool own;
    if (!JS_HasOwnPropertyById(cx, target, id, &own)) return false;
    if (own) return true;
    JS::RootedValue key(cx, JS::StringValue(id.toString()));
    return CallLegacyHook(cx, proxy, HOOK_NAMED_ITEM, key, JS::UndefinedHandleValue, v);
  }
  // an expando keeps the reflector alive (Reflector_addProperty)
  static void Preserve(JSObject* proxy) {
    int32_t node = js::GetProxyReservedSlot(proxy, LEGACY_SLOT_NODE).toInt32();
    if (tJs && size_t(node) < tJs->preserved.size()) tJs->preserved[node] = 1;
  }

  bool getOwnPropertyDescriptor(JSContext* cx, JS::HandleObject proxy, JS::HandleId id,
                                JS::MutableHandle<mozilla::Maybe<JS::PropertyDescriptor>> desc) const override {
    uint32_t index;
    JS::RootedValue v(cx);
    if (LegacyIndexOf(id, &index)) {
      if (!Item(cx, proxy, index, &v)) return false;
      if (!v.isUndefined()) {
        // writable when there is an indexed setter (the select's)
        unsigned attrs = JSPROP_ENUMERATE | (LegacyKindOf(proxy) == LEGACY_SELECT ? 0 : JSPROP_READONLY);
        desc.set(mozilla::Some(JS::PropertyDescriptor::Data(v, attrs)));
        return true;
      }
    } else {
      if (!Named(cx, proxy, id, &v)) return false;
      if (!v.isUndefined()) {
        desc.set(mozilla::Some(JS::PropertyDescriptor::Data(v, JSPROP_READONLY)));
        return true;
      }
    }
    return js::ForwardingProxyHandler::getOwnPropertyDescriptor(cx, proxy, id, desc);
  }
  bool defineProperty(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::Handle<JS::PropertyDescriptor> desc,
                      JS::ObjectOpResult& result) const override {
    uint32_t index;
    if (LegacyIndexOf(id, &index)) {
      // an index is never an expando: the indexed setter takes a data descriptor's value, ignoring
      // its attributes; anything else is refused
      if (LegacyKindOf(proxy) != LEGACY_SELECT || desc.isAccessorDescriptor()) return result.failNoIndexedSetter();
      JS::RootedValue key(cx, JS::NumberValue(index)), value(cx, desc.hasValue() ? desc.value() : JS::UndefinedValue()), ignored(cx);
      if (!CallLegacyHook(cx, proxy, HOOK_SET_INDEXED, key, value, &ignored)) return false;
      return result.succeed();
    }
    // a supported name with no named setter cannot be redefined (an expando of that name can)
    JS::RootedValue v(cx);
    if (!Named(cx, proxy, id, &v)) return false;
    if (!v.isUndefined()) return result.failNoNamedSetter();
    Preserve(proxy);
    return js::ForwardingProxyHandler::defineProperty(cx, proxy, id, desc, result);
  }
  // indices, the visible names, then the expandos
  bool ownPropertyKeys(JSContext* cx, JS::HandleObject proxy, JS::MutableHandleIdVector props) const override {
    JS::RootedValue length(cx);
    if (!CallLegacyHook(cx, proxy, HOOK_LENGTH, JS::UndefinedHandleValue, JS::UndefinedHandleValue, &length)) return false;
    uint32_t n = length.isNumber() ? uint32_t(length.toNumber()) : 0;
    for (uint32_t i = 0; i < n; i++) {
      if (!props.append(JS::PropertyKey::Int(int32_t(i)))) return false;
    }
    JS::RootedObject target(cx, js::GetProxyTargetObject(proxy));
    if (LegacyKindOf(proxy) == LEGACY_FORM) {
      JS::RootedValue names(cx);
      if (!CallLegacyHook(cx, proxy, HOOK_NAMES, JS::UndefinedHandleValue, JS::UndefinedHandleValue, &names)) return false;
      if (names.isObject()) {
        JS::RootedObject list(cx, &names.toObject());
        uint32_t count;
        if (!JS::GetArrayLength(cx, list, &count)) return false;
        JS::RootedValue name(cx);
        JS::RootedId id(cx);
        for (uint32_t i = 0; i < count; i++) {
          if (!JS_GetElement(cx, list, i, &name) || !JS_ValueToId(cx, name, &id)) return false;
          bool own;
          if (!JS_HasOwnPropertyById(cx, target, id, &own)) return false;
          if (!own && !props.append(id)) return false;
        }
      }
    }
    return js::GetPropertyKeys(cx, target, JSITER_OWNONLY | JSITER_HIDDEN | JSITER_SYMBOLS, props);
  }
  bool delete_(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::ObjectOpResult& result) const override {
    uint32_t index;
    JS::RootedValue v(cx);
    if (LegacyIndexOf(id, &index)) {
      if (!Item(cx, proxy, index, &v)) return false;
      return v.isUndefined() ? result.succeed() : result.failCantDelete();
    }
    if (!Named(cx, proxy, id, &v)) return false;
    if (!v.isUndefined()) return result.failCantDelete();
    return js::ForwardingProxyHandler::delete_(cx, proxy, id, result);
  }
  bool hasOwn(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, bool* bp) const override {
    JS::Rooted<mozilla::Maybe<JS::PropertyDescriptor>> desc(cx);
    if (!getOwnPropertyDescriptor(cx, proxy, id, &desc)) return false;
    *bp = desc.isSome();
    return true;
  }
  bool has(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, bool* bp) const override {
    if (!hasOwn(cx, proxy, id, bp)) return false;
    return *bp || js::ForwardingProxyHandler::has(cx, proxy, id, bp);
  }
  // Whether a read of `id` passes over the form's named items: the runtime's own script reads a member
  // that the form inherits, such as closest or parentNode.
  //
  // Gecko's C++ never sees a control of that name, so the runtime's script must not either (GAPS B631).
  // The page's scripts do. Asked before the hook, which would remember the name as used (past names map).
  static bool PassesOverNames(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, bool* passes) {
    *passes = false;
    if (LegacyKindOf(proxy) != LEGACY_FORM || !id.isString() || !CalledByRuntimeScript(cx)) return true;
    JS::RootedObject target(cx, js::GetProxyTargetObject(proxy));
    return JS_HasPropertyById(cx, target, id, passes);
  }
  bool get(JSContext* cx, JS::HandleObject proxy, JS::HandleValue receiver, JS::HandleId id,
           JS::MutableHandleValue vp) const override {
    uint32_t index;
    vp.setUndefined();
    if (LegacyIndexOf(id, &index)) {
      if (!Item(cx, proxy, index, vp)) return false;
    } else {
      bool passes;
      if (!PassesOverNames(cx, proxy, id, &passes)) return false;
      if (!passes && !Named(cx, proxy, id, vp)) return false;
    }
    if (!vp.isUndefined()) return true;
    return js::ForwardingProxyHandler::get(cx, proxy, receiver, id, vp);
  }
  // Web IDL's [[Set]]: the indexed setter when the receiver is the object; named properties are
  // ignored (LegacyPlatformObjectGetOwnProperty with ignoreNamedProps), so a built-in a name shadows
  // still runs its setter
  bool set(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::HandleValue v, JS::HandleValue receiver,
           JS::ObjectOpResult& result) const override {
    uint32_t index;
    if (LegacyIndexOf(id, &index)) {
      if (LegacyKindOf(proxy) == LEGACY_SELECT && receiver.isObject() && &receiver.toObject() == proxy) {
        JS::RootedValue key(cx, JS::NumberValue(index)), ignored(cx);
        if (!CallLegacyHook(cx, proxy, HOOK_SET_INDEXED, key, v, &ignored)) return false;
        return result.succeed();
      }
      JS::RootedValue item(cx);
      if (!Item(cx, proxy, index, &item)) return false;
      if (!item.isUndefined()) return result.failReadOnly();
    }
    return js::ForwardingProxyHandler::set(cx, proxy, id, v, receiver, result);
  }
  bool getOwnEnumerablePropertyKeys(JSContext* cx, JS::HandleObject proxy, JS::MutableHandleIdVector props) const override {
    return js::BaseProxyHandler::getOwnEnumerablePropertyKeys(cx, proxy, props);
  }
  bool enumerate(JSContext* cx, JS::HandleObject proxy, JS::MutableHandleIdVector props) const override {
    return js::BaseProxyHandler::enumerate(cx, proxy, props);
  }
  // Gecko's DOM proxies cannot be made non-extensible
  bool preventExtensions(JSContext* cx, JS::HandleObject proxy, JS::ObjectOpResult& result) const override {
    return result.failCantPreventExtensions();
  }
  bool isExtensible(JSContext* cx, JS::HandleObject proxy, bool* extensible) const override {
    *extensible = true;
    return true;
  }
};
const char LegacyReflectorHandler::family = 0;
static const LegacyReflectorHandler kLegacyReflectorHandler;

// The legacy kind of the element whose prototype slot is `slot` (0 for an ordinary reflector)
static int LegacyKindOfSlot(int slot) {
  static const int select = SLOT_HTML_INTERFACES + [] {
    for (int i = 0; i < HTML_INTERFACE_COUNT; i++) if (!strcmp(kHTMLInterfaceNames[i], "HTMLSelectElement")) return i;
    return -1000;
  }();
  static const int form = SLOT_HTML_INTERFACES + [] {
    for (int i = 0; i < HTML_INTERFACE_COUNT; i++) if (!strcmp(kHTMLInterfaceNames[i], "HTMLFormElement")) return i;
    return -1000;
  }();
  return slot == select ? LEGACY_SELECT : slot == form ? LEGACY_FORM : 0;
}

// A new reflector of node `id` with prototype `proto`: a legacy platform object's proxy for a
// select or form, otherwise an ordinary object of kReflectorClass
static JSObject* NewReflector(JSContext* cx, uint32_t id, int slot, JS::HandleObject proto) {
  if (int kind = LegacyKindOfSlot(slot)) {
    JS::RootedObject target(cx, JS_NewObjectWithGivenProto(cx, nullptr, proto));
    if (!target) return nullptr;
    js::ProxyOptions options;
    options.setClass(&kLegacyReflectorClass).setLazyProto(true);
    JS::RootedValue targetValue(cx, JS::ObjectValue(*target));
    JSObject* proxy = js::NewProxyObject(cx, &kLegacyReflectorHandler, targetValue, nullptr, options);
    if (!proxy) return nullptr;
    js::SetProxyReservedSlot(proxy, LEGACY_SLOT_NODE, JS::Int32Value(int32_t(id)));
    js::SetProxyReservedSlot(proxy, LEGACY_SLOT_KIND, JS::Int32Value(kind));
    return proxy;
  }
  JSObject* obj = JS_NewObjectWithGivenProto(cx, &kReflectorClass, proto);
  if (obj) JS_SetReservedSlot(obj, 0, JS::Int32Value(int32_t(id)));
  return obj;
}

// The node id of reflector `obj` (either kind), 0 when it is not a reflector
static uint32_t ReflectorNode(JSObject* obj) {
  const JSClass* clasp = JS::GetClass(obj);
  if (clasp == &kReflectorClass) return uint32_t(JS::GetReservedSlot(obj, 0).toInt32());
  if (clasp == &kLegacyReflectorClass) return uint32_t(js::GetProxyReservedSlot(obj, LEGACY_SLOT_NODE).toInt32());
  return 0;
}

static bool EnsureHTMLInterface(JSContext* cx, JS::HandleObject global, int i);
static void CallWindowHook(JSContext* cx, JS::HandleObject global, const char* name, const JS::HandleValueArray& args);

// The reflector of node `id` (null for 0): the cached one, or a new one put in the cache.
static bool Wrap(JSContext* cx, uint32_t id, JS::MutableHandleValue rval) {
  if (id == 0) {
    rval.setNull();
    return true;
  }
  MrtJs* js = tJs;
  if (id < js->cache.size() && js->cache[id]) {
    rval.setObject(*js->cache[id].get());
    return js->windows.empty() || JS_WrapValue(cx, rval);
  }
  // the reflector is made in the global of the node's document's window, with its prototypes (Gecko's
  // GetParentObject); a node of a document without a window, in the current one
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  if (!js->windows.empty()) {
    if (JSObject* g = WindowGlobalForDoc(mrt_dom_node_document(js->host, id))) global = g;
  }
  mozilla::Maybe<JSAutoRealm> realm;
  if (global != JS::CurrentGlobalOrNull(cx)) realm.emplace(cx, global);
  int slot = ProtoSlotOf(id);
  if (slot >= SLOT_HTML_INTERFACES && !EnsureHTMLInterface(cx, global, slot - SLOT_HTML_INTERFACES)) return false;
  JS::RootedObject proto(cx, &JS::GetReservedSlot(global, slot).toObject());
  JS::RootedObject obj(cx, NewReflector(cx, id, slot, proto));
  if (!obj) return false;
  if (id >= js->cache.size()) {
    size_t n = std::max<size_t>(id + 1, js->cache.size() * 2);
    js->cache.resize(n);
    js->preserved.resize(n);
  }
  js->cache[id] = obj;
  realm.reset();
  rval.setObject(*obj);
  return JS_WrapValue(cx, rval);
}

// The node id of a value that is a reflector, 0 otherwise.
static uint32_t NodeOf(JS::HandleValue v) {
  if (!v.isObject()) return 0;
  JSObject* obj = &v.toObject();
  // A node from another compartment is an engine wrapper around its reflector. Unwrap only
  // permitted CCWs, never user-created Proxies or denied security wrappers (B274, 385a3).
  if (js::IsCrossCompartmentWrapper(obj)) {
    obj = js::CheckedUnwrapStatic(obj);
    if (!obj) return 0;
  }
  return ReflectorNode(obj);
}

// ---- exceptions (Web IDL #js-exceptions) ----
//
// A native throws through these, never through JS_ReportErrorUTF8, which makes a plain Error.

// The one message of ThrowTypeError and ThrowRangeError: Gecko's dom/bindings/Errors.msg approach,
// a format string whose exception type is the realm's TypeError or RangeError.
enum MrtErrorNumber : unsigned { MRT_MSG_TYPEERR, MRT_MSG_RANGEERR, MRT_MSG_COUNT };
static const JSErrorFormatString kMrtErrorFormats[MRT_MSG_COUNT] = {
    {"MRT_MSG_TYPEERR", "{0}", 1, JSEXN_TYPEERR},
    {"MRT_MSG_RANGEERR", "{0}", 1, JSEXN_RANGEERR},
};
static const JSErrorFormatString* GetMrtErrorMessage(void*, unsigned aNumber) {
  return aNumber < MRT_MSG_COUNT ? &kMrtErrorFormats[aNumber] : nullptr;
}

static std::string FormatMessage(const char* aFormat, va_list aArgs) {
  char buf[1024];
  vsnprintf(buf, sizeof buf, aFormat, aArgs);
  return buf;
}

static bool ThrowSimpleException(JSContext* cx, unsigned aNumber, const std::string& aMessage) {
  JS_ReportErrorNumberUTF8(cx, GetMrtErrorMessage, nullptr, aNumber, aMessage.c_str());
  return false;
}

// Throws a TypeError of the current realm with a printf-formatted message; false, for the native to
// return.
[[gnu::format(printf, 2, 3)]] static bool ThrowTypeError(JSContext* cx, const char* aFormat, ...) {
  va_list args;
  va_start(args, aFormat);
  std::string message = FormatMessage(aFormat, args);
  va_end(args);
  return ThrowSimpleException(cx, MRT_MSG_TYPEERR, message);
}

static bool ThrowNativeDOMException(JSContext* cx, const char* aName, const std::string& aText);

// Throws a new DOMException named `aName` of the current realm (ErrorResult::ThrowDOMException), with
// a printf-formatted message; false, for the native to return. The realm's own DOMException
// (native_interfaces.h), whatever the page did to window.DOMException.
[[gnu::format(printf, 3, 4)]] static bool ThrowNamedDOMException(JSContext* cx, const char* aName, const char* aFormat, ...) {
  va_list args;
  va_start(args, aFormat);
  std::string text = FormatMessage(aFormat, args);
  va_end(args);
  return ThrowNativeDOMException(cx, aName, text);
}

// The DOMException for one of mrt_dom's insertion/removal results: 1 HierarchyRequestError,
// otherwise NotFoundError (Gecko's messages).
static bool ThrowDOMException(JSContext* cx, int32_t code) {
  return code == 1 ? ThrowNamedDOMException(cx, "HierarchyRequestError", "Node cannot be inserted at the specified point in the hierarchy")
                   : ThrowNamedDOMException(cx, "NotFoundError", "The node to be removed is not a child of this node");
}

static bool ThrowNotImplementing(JSContext* cx, const JS::CallArgs& args);
static bool Global_mrtGuard(JSContext* cx, unsigned argc, JS::Value* vp);
static bool Global_mrtIsGuard(JSContext* cx, unsigned argc, JS::Value* vp);
static bool Global_mrtIsNativeFunction(JSContext* cx, unsigned argc, JS::Value* vp);
static bool DefineBindingProbe(JSContext* cx, JS::HandleObject global);

// (native_nodes.h: whether a value is bridge.js's Attr, and its Attr adapters until stage 5)
static bool IsAttrValue(JSContext* cx, JS::HandleValue v, bool* isAttr);
static bool CallAttrAdapter(JSContext* cx, const char* name, const JS::HandleValueArray& args, JS::MutableHandleValue rval);

// The node `this` stands for; throws a TypeError when `this` is not a node (a brand check).
static bool ThisNode(JSContext* cx, const JS::CallArgs& args, uint32_t* id) {
  *id = NodeOf(args.thisv());
  if (!*id) return ThrowNotImplementing(cx, args);
  return true;
}

static bool ArgNode(JSContext* cx, const JS::CallArgs& args, unsigned i, uint32_t* id, bool nullable = false) {
  if (nullable && args.get(i).isNullOrUndefined()) {
    *id = 0;
    return true;
  }
  *id = NodeOf(args.get(i));
  if (!*id) {
    ThrowTypeError(cx, "argument %u is not a Node", i + 1);
    return false;
  }
  return true;
}

// ---- custom elements: upgrades and reactions (dom/base/CustomElementRegistry.cpp) ----
//
// Translated from Gecko, with its names. The DOM side is the node's custom element state
// (mrt_dom_ce_state); everything else is here. See DESIGN "Custom elements, as built".

// Connected: the shadow-including root is a window document (a shadow tree is connected when its
// host is).
static bool IsConnected(uint32_t aNode) {
  while (uint32_t parent = mrt_dom_link(tJs->host, aNode, LINK_SHADOW_INCLUDING_PARENT)) aNode = parent;
  return mrt_dom_kind(tJs->host, aNode) == KIND_DOCUMENT && WindowGlobalForDoc(aNode);
}

static std::string LocalName(uint32_t aElement) {
  const char* s;
  size_t len;
  mrt_dom_name(tJs->host, aElement, &s, &len);
  return std::string(s, len);
}

// The next node of a subtree in shadow-including tree order, or 0 past its end: a host's shadow
// root and its tree come right after the host, before the host's children (the DOM's
// "shadow-including descendant", which the custom element steps walk). Template contents are not in
// it.
static uint32_t NextInSubtree(uint32_t aNode, uint32_t aRoot) {
  void* h = tJs->host;
  if (uint32_t root = mrt_dom_link(h, aNode, LINK_SHADOW_ROOT)) return root;
  if (uint32_t first = mrt_dom_link(h, aNode, LINK_FIRST)) return first;
  uint32_t n = aNode;
  while (n && n != aRoot) {
    if (uint32_t next = mrt_dom_link(h, n, LINK_NEXT)) return next;
    uint32_t parent = mrt_dom_link(h, n, LINK_PARENT);
    if (!parent) {
      // the end of a shadow tree: on to its host's children
      uint32_t host = mrt_dom_link(h, n, LINK_HOST);
      if (!host) return 0;
      if (uint32_t first = mrt_dom_link(h, host, LINK_FIRST)) return first;
      parent = host;
    }
    n = parent;
  }
  return 0;
}

// The next node in tree order inside one tree (no shadow trees), or 0 past the subtree's end.
static uint32_t NextInTree(uint32_t aNode, uint32_t aRoot) {
  if (uint32_t first = mrt_dom_link(tJs->host, aNode, LINK_FIRST)) return first;
  for (uint32_t n = aNode; n && n != aRoot; n = mrt_dom_link(tJs->host, n, LINK_PARENT)) {
    if (uint32_t next = mrt_dom_link(tJs->host, n, LINK_NEXT)) return next;
  }
  return 0;
}

static CustomElementDefinition* GetCustomElementDefinition(uint32_t aElement) {
  auto it = tJs->ce.mElementDefinition.find(aElement);
  return it == tJs->ce.mElementDefinition.end() ? nullptr : it->second;
}

// The registry of document `aDoc`'s window (Document::GetCustomElementRegistry), made at its first
// use; null for a document without a window of its own (createHTMLDocument, DOMParser, a template's
// contents owner), whose elements are never upgraded, as in Gecko.
static CustomElementRegistryData* RegistryForDoc(uint32_t aDoc) {
  if (!aDoc) return nullptr;
  auto it = tJs->ce.mRegistries.find(aDoc);
  if (it != tJs->ce.mRegistries.end()) return it->second.get();
  bool hasWindow = aDoc == 1;
  for (auto& w : tJs->windows) hasWindow = hasWindow || w.doc == aDoc;
  if (!hasWindow) return nullptr;
  auto& registry = tJs->ce.mRegistries[aDoc] = std::make_unique<CustomElementRegistryData>();
  registry->mDoc = aDoc;
  return registry.get();
}

// The document of the window whose global is `aGlobal`, 0 if it is not a window's.
static uint32_t DocOfWindowGlobal(JSObject* aGlobal) {
  if (aGlobal == *tJs->global) return 1;
  for (auto& w : tJs->windows)
    if (*w.global == aGlobal) return w.doc;
  return 0;
}

// The registry of the window of the current global (the HTML element constructor's "current global
// object", the realm of the native called).
static CustomElementRegistryData* CurrentRegistry(JSContext* cx) {
  JSObject* global = JS::CurrentGlobalOrNull(cx);
  return global ? RegistryForDoc(DocOfWindowGlobal(global)) : nullptr;
}

// CustomElementRegistry::LookupCustomElementDefinition for an HTML element of local name
// `aLocalName` and is value `aIs` ("" for none), in the registry of document `aDoc`'s window: the
// definition of its type (the local name if it is a valid custom element name, else the is value,
// as NewXULOrHTMLElement picks typeAtom) whose local name is the element's.
static CustomElementDefinition* LookupCustomElementDefinition(uint32_t aDoc, const std::string& aLocalName,
                                                              const std::string& aIs = std::string()) {
  CustomElementRegistryData* registry = tJs->ce.mDefinitionCount ? RegistryForDoc(aDoc) : nullptr;
  if (!registry) return nullptr;
  const std::string& type = mrt_dom_is_custom_element_name(aLocalName.data(), aLocalName.size()) ? aLocalName : aIs;
  if (type.empty()) return nullptr;
  auto it = registry->mCustomDefinitions.find(type);
  return it == registry->mCustomDefinitions.end() || it->second->mLocalName != aLocalName ? nullptr : it->second;
}

// The definition named `aName` in a registry (mCustomDefinitions), whatever its local name: get()
// and whenDefined()'s.
static CustomElementDefinition* DefinitionNamed(CustomElementRegistryData* aRegistry, const std::string& aName) {
  if (!aRegistry) return nullptr;
  auto it = aRegistry->mCustomDefinitions.find(aName);
  return it == aRegistry->mCustomDefinitions.end() ? nullptr : it->second;
}

// An element's is value (CustomElementData's type for a customized built-in element): what
// createElement's `is` option gave, else the `is` attribute of an element the parser made or of a
// copy of one, which the arena gave an undefined custom element state (mrt_dom init_ce_state); ""
// for none. (Gecko keeps the value the element was made with; here a later change of the attribute
// changes it.)
static std::string IsValueOf(uint32_t aElement) {
  auto it = tJs->ce.mIsValue.find(aElement);
  if (it != tJs->ce.mIsValue.end()) return it->second;
  if (mrt_dom_ce_state(tJs->host, aElement) == CE_UNCUSTOMIZED) return std::string();
  const char* s;
  size_t len;
  if (!mrt_dom_get_attr_ns(tJs->host, aElement, "", 0, "is", 2, &s, &len)) return std::string();
  return std::string(s, len);
}

// The definition for element `aElement`'s name and is value in its document's registry.
static CustomElementDefinition* LookupCustomElementDefinitionFor(uint32_t aElement) {
  return LookupCustomElementDefinition(mrt_dom_node_document(tJs->host, aElement), LocalName(aElement), IsValueOf(aElement));
}

// CustomElementRegistry::LookupCustomElementDefinition by constructor. A scan: a page defines a few
// hundred at most, and a moving GC would invalidate a map keyed by the object's address.
static CustomElementDefinition* LookupCustomElementDefinition(CustomElementRegistryData* aRegistry, JSObject* aConstructor) {
  if (!aRegistry) return nullptr;
  for (auto& def : aRegistry->mDefinitions) {
    if (def->mConstructor == aConstructor) return def.get();
  }
  return nullptr;
}

// The runtime's report observer (prelude.js __mrt.reported, the driver's helper) is told of an
// exception the C++ layer wrote to the console itself: `aWhat` is the line's lead, as
// "uncaught exception in a MutationObserver callback:". A window's only; nothing is kept.
static void NotifyReported(JSContext* cx, const std::string& aWhat, JS::HandleValue aExn) {
  if (tJs->worker) return;
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  JS::RootedValue mrt(cx), fn(cx), rval(cx);
  if (!global || !JS_GetProperty(cx, global, "__mrt", &mrt) || !mrt.isObject()) return JS_ClearPendingException(cx);
  JS::RootedObject mrtObj(cx, &mrt.toObject());
  if (!JS_GetProperty(cx, mrtObj, "reported", &fn) || !fn.isObject()) return JS_ClearPendingException(cx);
  JS::RootedValueArray<2> args(cx);
  JSString* what = JS_NewStringCopyN(cx, aWhat.data(), aWhat.size());
  if (!what) return JS_ClearPendingException(cx);
  args[0].setString(what);
  args[1].set(aExn);
  if (!JS_CallFunctionValue(cx, mrtObj, fn, args, &rval)) JS_ClearPendingException(cx);
}

// The runtime's console line for an uncaught exception it could not report at a window (no bridge,
// a worker, a closed window): `aWhat` and the value, with its stack.
static void ConsoleReport(JSContext* cx, const std::string& aWhat, JS::HandleValue aExn) {
  std::string line = aWhat + " ", part;
  if (ArgUTF8(cx, aExn, part)) line += part;
  JS::RootedValue stack(cx);
  if (aExn.isObject()) {
    JS::RootedObject obj(cx, &aExn.toObject());
    if (JS_GetProperty(cx, obj, "stack", &stack) && stack.isString() && ArgUTF8(cx, stack, part)) line += "\n" + part;
  }
  JS_ClearPendingException(cx);
  mrt_console(tJs->host, line.data(), line.size());
  NotifyReported(cx, aWhat, aExn);
}

// Whether `v` is an Error object (ErrorObject, through a wrapper)
static bool IsErrorValue(JSContext* cx, JS::HandleValue v) {
  if (!v.isObject()) return false;
  JS::RootedObject obj(cx, &v.toObject());
  js::ESClass cls;
  if (!JS::GetBuiltinClass(cx, obj, &cls)) {
    JS_ClearPendingException(cx);
    return false;
  }
  return cls == js::ESClass::Error;
}

// ---- the slow-script limit (GAPS B448) ----
//
// Firefox asks the user about a script that has run for dom.max_script_run_time (10 s) and ends it
// when they say so. Here a watchdog thread requests an interrupt of each JS thread whose task has
// run for a second or more, once a second. From the limit on, the interrupt asks the driver
// (`slowScript`), which asks its viewer or decides by itself, and "stop" ends the script
// uncatchably. The thread sleeps without a timeout while no task runs; a page that only waits for
// its driver costs it about two wakeups a second.
struct SlowScriptWatchdog {
  std::mutex lock;
  std::condition_variable wake;
  std::vector<MrtJs*> contexts;     // the page's and its workers'
  std::atomic<bool> parked{false};  // waiting for a task to begin
};
// (never destroyed: its thread may still wait on it while the process exits)
static SlowScriptWatchdog* sSlowScripts = nullptr;

static int64_t SteadyNs() {
  return std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now().time_since_epoch()).count();
}

// The limit in ms: MRT_SLOW_SCRIPT_MS, else Firefox's 10 s; 0 is no limit, as for Firefox's pref.
static int64_t SlowScriptLimitMs() {
  static const int64_t sLimit = [] {
    const char* v = getenv("MRT_SLOW_SCRIPT_MS");
    return v && *v ? int64_t(atoll(v)) : int64_t(10000);
  }();
  return sLimit;
}

static void SlowScriptWatchdogLoop(SlowScriptWatchdog* w) {
  const int64_t tick = 1000000000;
  std::unique_lock<std::mutex> guard(w->lock);
  for (;;) {
    bool running = false;
    const int64_t now = SteadyNs();
    for (MrtJs* js : w->contexts) {
      const int64_t start = js->taskStart.load();
      if (!start) continue;
      running = true;
      if (now - start >= tick) JS_RequestInterruptCallback(js->cx);
    }
    if (running) {
      w->wake.wait_for(guard, std::chrono::nanoseconds(tick));
      continue;
    }
    // Parked, then the tasks looked at again: one that began in between either is seen here or sees
    // `parked` and wakes this thread (SlowScriptTask).
    w->parked.store(true);
    bool began = std::any_of(w->contexts.begin(), w->contexts.end(), [](MrtJs* js) { return js->taskStart.load() != 0; });
    if (!began) w->wake.wait(guard, [w] { return !w->parked.load(); });
    w->parked.store(false);
  }
}

// One task of `js`, for the slow-script limit: the outermost evaluation the driver's loop makes.
struct MOZ_RAII SlowScriptTask {
  explicit SlowScriptTask(MrtJs* js) : mJs(js), mDepth(js->callbackDepth), mOutermost(js->taskStart.load() == 0) {
    if (!mOutermost) return;
    js->taskStart.store(SteadyNs());
    if (sSlowScripts && sSlowScripts->parked.load()) {
      std::lock_guard<std::mutex> guard(sSlowScripts->lock);
      sSlowScripts->parked.store(false);
      sSlowScripts->wake.notify_all();
    }
  }
  ~SlowScriptTask() {
    if (!mOutermost) return;
    mJs->taskStart.store(0);
    mJs->scriptStopped = false;
    // (a script ended uncatchably skipped its __mrtLeaveCallback)
    mJs->callbackDepth = mDepth;
  }
  MrtJs* mJs;
  uint32_t mDepth;
  bool mOutermost;
};

// Time the JS thread waits outside script (a bridge reply, a worker's turn), not counted as the script's.
struct MOZ_RAII OutsideScript {
  OutsideScript() : mBegan(SteadyNs()) {}
  ~OutsideScript() {
    if (tJs && tJs->taskStart.load()) tJs->taskStart.fetch_add(SteadyNs() - mBegan);
  }
  int64_t mBegan;
};

// Whether the page code of window `aGlobal` is blocked (BlockScripts).
static bool ScriptsBlocked(JSObject* aGlobal) {
  return std::any_of(tJs->blockedGlobals.begin(), tJs->blockedGlobals.end(), [aGlobal](auto& g) { return g->get() == aGlobal; });
}

// Blocks the page code of the window whose script was just stopped, as Firefox does
// (dom.global_stop_script, xpc::Scriptability::Block; GAPS B460).
//
// Without it a page that starts its endless loop from an interval hung again after each stop. The
// block lasts until the window gets another document. What calls page code asks IsBlockedCallback
// or ScriptsBlocked first, and the runtime's own functions go on, so links, forms, scrolling and
// image loads still work. The page's other windows are not blocked. A worker, which Firefox's limit
// does not cover, is closed instead when its task ends (CloseStoppedWorker).
static void BlockScripts(JSContext* cx) {
  MrtJs* js = tJs;
  // (the engine's job loop asks nobody before a job: it stops after this one, and RunMicrotasks
  // goes on with the rest)
  js::StopDrainingJobQueue(cx);
  js->jobsPaused = true;
  if (js->worker) {
    js->workerStopped = true;
    return;
  }
  JSObject* global = JS::CurrentGlobalOrNull(cx);
  if (!global || ScriptsBlocked(global)) return;
  js->blockedGlobals.push_back(std::make_unique<JS::PersistentRootedObject>(cx, global));
}

// Whether `aCallback` (a function, or an object with a method to call) is page code of a blocked
// window, so that it must not be called. The runtime's own functions and natives never are.
static bool IsBlockedCallback(JSContext* cx, JSObject* aCallback) {
  if (tJs->blockedGlobals.empty() || !aCallback) return false;
  JS::RootedObject callback(cx, js::UncheckedUnwrap(aCallback));
  while (JS_ObjectIsBoundFunction(callback)) callback = js::UncheckedUnwrap(JS_GetBoundFunctionTarget(callback));
  if (JS_IsDeadWrapper(callback) || !ScriptsBlocked(JS::GetNonCCWObjectGlobal(callback))) return false;
  if (!JS_ObjectIsFunction(callback)) return true;
  JSAutoRealm ar(cx, callback);
  JS::RootedFunction fun(cx, JS_GetObjectFunction(callback));
  JSScript* script = JS_GetFunctionScript(cx, fun);
  const char* filename = script ? JS_GetScriptFilename(script) : nullptr;
  if (!filename || !strcmp(filename, "prelude.js") || !strcmp(filename, "bridge.js")) return false;
  // (the driver's scripts and what they compile, "eval-before line 292 > Function": page.evaluate
  // works on a stopped page, as Firefox's tools do)
  for (const char* own : {"driver", "eval-before", "eval-after"}) {
    size_t len = strlen(own);
    if (!strncmp(filename, own, len) && (!filename[len] || filename[len] == ' ')) return false;
  }
  return true;
}

// Whether microtask `aJob` would run page code of a blocked window: a promise reaction's handler, the
// async function it resumes, or a thenable's `then`.
//
// The engine has no API for a job's function, so this reads the reserved slots of its records:
// PromiseReactionRecord and ThenableJob (js/src/builtin/Promise.cpp) and AbstractGeneratorObject's
// callee (js/src/vm/GeneratorObject.h) at the pinned revision. A record of another shape runs.
static bool IsBlockedJob(JSContext* cx, JSObject* aJob) {
  JSObject* job = js::UncheckedUnwrap(aJob);
  if (JS_IsDeadWrapper(job)) return false;
  const JSClass* clasp = JS::GetClass(job);
  JS::Value callback;
  if (!strcmp(clasp->name, "ThenableJob") && JSCLASS_RESERVED_SLOTS(clasp) == 7) {
    callback = JS::GetReservedSlot(job, 5);  // Then
  } else if (!strcmp(clasp->name, "PromiseReactionRecord") && JSCLASS_RESERVED_SLOTS(clasp) == 11) {
    const JS::Value flagsValue = JS::GetReservedSlot(job, 9);  // Flags
    const int32_t flags = flagsValue.isInt32() ? flagsValue.toInt32() : 0;
    if (flags & (0x8 | 0x10)) {  // REACTION_FLAG_ASYNC_FUNCTION, REACTION_FLAG_ASYNC_GENERATOR
      const JS::Value generator = JS::GetReservedSlot(job, 10);
      if (generator.isObject()) callback = JS::GetReservedSlot(js::UncheckedUnwrap(&generator.toObject()), 0);  // CALLEE_SLOT
    } else if (!(flags & 0x4)) {  // (REACTION_FLAG_DEFAULT_RESOLVING_HANDLER calls nothing)
      callback = JS::GetReservedSlot(job, flags & 0x2 ? 5 : 6);  // REACTION_FLAG_FULFILLED: OnFulfilled, else OnRejected
    }
  }
  return callback.isObject() && IsBlockedCallback(cx, &callback.toObject());
}

static void ReportPending(MrtJs* js);

// The microtask that pauses the engine's job loop (RunMicrotasks).
static bool PauseJobs(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgsFromVp(argc, vp).rval().setUndefined();
  js::StopDrainingJobQueue(cx);
  return true;
}

// Runs the microtasks. While a window is blocked, its page's jobs are dropped, as Gecko drops them
// (a promise job's CallbackObject::CallSetup finds the script forbidden).
//
// The engine's own loop, js::RunJobs, asks nobody, so the jobs are run here one by one. It is still
// needed for what off-thread tasks (WebAssembly's compiles) settle: it takes those first, and then a
// PauseJobs that was queued before them stops it, so that their jobs are run here too.
static void RunMicrotasks(JSContext* cx) {
  MrtJs* js = tJs;
  if (js->blockedGlobals.empty() && !js->workerStopped) js::RunJobs(cx);
  if (js->workerStopped || (js->blockedGlobals.empty() && !js->jobsPaused)) return;
  JS::RootedValue entry(cx);
  JS::RootedObject job(cx);
  do {
    js->jobsPaused = false;
    while (JS::HasAnyMicroTasks(cx)) {
      entry = JS::DequeueNextMicroTask(cx);
      job = JS::ToMaybeWrappedJSMicroTask(entry);
      JSObject* global = job ? JS::GetExecutionGlobalFromJSMicroTask(job) : nullptr;
      if (!global || IsBlockedJob(cx, job)) continue;
      JSAutoRealm ar(cx, global);
      if (!JS::RunJSMicroTask(cx, job) && JS_IsExceptionPending(cx)) {
        js->errors++;
        ReportPending(js);
      }
    }
    js::RestartDrainingJobQueue(cx);
    JS::RootedObject settled(cx, JS::CallOriginalPromiseResolve(cx, JS::UndefinedHandleValue));
    JSFunction* fun = JS_NewFunction(cx, PauseJobs, 1, 0, "PauseJobs");
    JS::RootedObject pause(cx, fun ? JS_GetFunctionObject(fun) : nullptr);
    if (!settled || !pause || !JS::AddPromiseReactions(cx, settled, pause, pause)) {
      JS_ClearPendingException(cx);  // (out of memory)
      return;
    }
    js::RunJobs(cx);
    js::RestartDrainingJobQueue(cx);
  } while (JS::HasAnyMicroTasks(cx));
}

// The interrupt callback: false ends the running script, uncatchably.
//
// The driver is asked at each interrupt from the limit on, so a "stop" takes effect within a second
// of the user's click. A script that is ended leaves Firefox's console line; the clock starts again
// for what the task still runs after it (the runtime's own part, other windows' callbacks).
static bool SlowScriptInterrupt(JSContext* cx) {
  MrtJs* js = tJs;
  if (js && js->cx == cx && js->workerEnded) {
    JS_RequestInterruptCallback(cx);  // (for the next script)
    return false;
  }
  if (!js || js->cx != cx || !js->taskStart.load() || SlowScriptLimitMs() <= 0) return true;
  const int64_t ms = (SteadyNs() - js->taskStart.load()) / 1000000;
  if (ms < SlowScriptLimitMs()) return true;
  std::string request = "{\"op\":\"slowScript\",\"ms\":" + std::to_string(ms) + (js->worker ? ",\"worker\":true}" : "}");
  const char* out = nullptr;
  size_t len = 0;
  {
    OutsideScript waiting;
    if (!mrt_bridge(js->host, request.data(), request.size(), false, &out, &len)) return true;
  }
  const std::string_view reply(out, len);
  if (reply.find("\"stop\": true") == std::string_view::npos && reply.find("\"stop\":true") == std::string_view::npos) return true;
  std::string line = "Script terminated by timeout at:\n";
  JS::RootedObject stack(cx);
  JS::RootedString text(cx);
  if (JS::CaptureCurrentStack(cx, &stack, JS::StackCapture(JS::MaxFrames(64))) && stack && JS::BuildStackString(cx, nullptr, stack, &text) && text) {
    JS::RootedValue value(cx, JS::StringValue(text));
    std::string part;
    if (ArgUTF8(cx, value, part)) line += part;
  }
  JS_ClearPendingException(cx);
  mrt_console(js->host, line.data(), line.size());
  js->errors++;
  js->taskStart.store(SteadyNs());
  js->scriptStopped = true;
  BlockScripts(cx);
  return false;
}

// Whether a failed call of page code is a script the slow-script limit ended and this is the
// outermost page code on the stack: the caller then goes on as if the callback had returned. Further
// in, the failure goes up, so the whole script ends and not only the callback the interrupt met.
static bool StoppedScriptEndsHere(JSContext* cx) {
  if (!tJs->scriptStopped || JS_IsExceptionPending(cx) || tJs->callbackDepth > 1 || tJs->performingCheckpoint) return false;
  tJs->scriptStopped = false;
  return true;
}

static void WatchSlowScripts(MrtJs* js) {
  JS_AddInterruptCallback(js->cx, SlowScriptInterrupt);
  static std::once_flag sOnce;
  std::call_once(sOnce, [] {
    sSlowScripts = new SlowScriptWatchdog();
    std::thread(SlowScriptWatchdogLoop, sSlowScripts).detach();
  });
  std::lock_guard<std::mutex> guard(sSlowScripts->lock);
  sSlowScripts->contexts.push_back(js);
}

static void UnwatchSlowScripts(MrtJs* js) {
  if (!sSlowScripts) return;
  std::lock_guard<std::mutex> guard(sSlowScripts->lock);
  std::erase(sSlowScripts->contexts, js);
}

// Reports `aExn`, an exception a callback of the page's threw that nobody caught, at the window of
// `aWhere`'s realm (the callback function, the listener object; null: the current window), as
// Gecko's CallbackObject::CallSetup (eReportExceptions) and AutoEntryScript report it: that window's
// __mrt.reportUncaught (bridge.js) fires the ErrorEvent and writes the console line led by `aWhat`
// unless the event is cancelled. `aStack`, the exception's stack when the C++ layer caught it, gives
// the place of a thrown value that is not an Error (JS::ErrorReportBuilder's, as Gecko's report
// takes it); with `aNoPlace` there is none (the builder's empty file, line 0, column 1). A worker's goes to the worker's error report; a closed window's, or one of a window
// without a bridge, to the console.
static void ReportExceptionAt(JSContext* cx, JS::HandleObject aWhere, JS::HandleValue aExn, JS::HandleObject aStack,
                              const std::string& aWhat, bool aNoPlace = false) {
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  if (aWhere) {
    // (a revoked proxy's is the realm it was made in)
    global = JS::GetNonCCWObjectGlobal(js::ToWindowIfWindowProxy(js::UncheckedUnwrap(aWhere)));
  }
  MrtJs::FrameWindow* w = global ? FrameWindowOf(global) : nullptr;
  if (tJs->worker) {
    // the worker's error report (bridge.js: an ErrorEvent at its global, then its Worker)
    JS::RootedObject current(cx, JS::CurrentGlobalOrNull(cx));
    JS::RootedValue mrt(cx), fn(cx), rval(cx);
    if (current && JS_GetProperty(cx, current, "__mrt", &mrt) && mrt.isObject()) {
      JS::RootedObject mrtObj(cx, &mrt.toObject());
      if (JS_GetProperty(cx, mrtObj, "workerError", &fn) && fn.isObject() &&
          JS_CallFunctionValue(cx, mrtObj, fn, JS::HandleValueArray(aExn), &rval)) {
        return;
      }
    }
    JS_ClearPendingException(cx);
    return ConsoleReport(cx, aWhat, aExn);
  }
  if (!global || (w && w->closed)) return ConsoleReport(cx, aWhat, aExn);
  JS::RootedValue at(cx);
  if (aNoPlace && !IsErrorValue(cx, aExn)) {
    JS::RootedValueArray<3> parts(cx);
    parts[0].setString(JS_GetEmptyString(cx));
    parts[1].setInt32(0);
    parts[2].setInt32(1);
    if (JSObject* array = JS::NewArrayObject(cx, parts)) at.setObject(*array);
    JS_ClearPendingException(cx);
  } else if (aStack && !IsErrorValue(cx, aExn)) {
    JS::ExceptionStack exnStack(cx, aExn, aStack);
    JS::ErrorReportBuilder builder(cx);
    if (builder.init(cx, exnStack, JS::ErrorReportBuilder::NoSideEffects) && builder.report() &&
        builder.report()->filename) {
      const JSErrorReport* r = builder.report();
      JS::RootedValueArray<3> parts(cx);
      if (JSString* file = JS_NewStringCopyZ(cx, r->filename.c_str())) {
        parts[0].setString(file);
        parts[1].setNumber(r->lineno);
        parts[2].setNumber(r->column.oneOriginValue());
        if (JSObject* array = JS::NewArrayObject(cx, parts)) at.setObject(*array);
      }
    }
    JS_ClearPendingException(cx);
  }
  {
    JSAutoRealm ar(cx, global);
    JS::RootedValue mrt(cx), fn(cx), rval(cx);
    JS::RootedValueArray<3> args(cx);
    args[0].set(aExn);
    args[2].set(at);
    JSString* what = JS_NewStringCopyN(cx, aWhat.data(), aWhat.size());
    if (what && JS_WrapValue(cx, args[0]) && JS_WrapValue(cx, args[2]) && JS_GetProperty(cx, global, "__mrt", &mrt) &&
        mrt.isObject()) {
      args[1].setString(what);
      JS::RootedObject mrtObj(cx, &mrt.toObject());
      if (JS_GetProperty(cx, mrtObj, "reportUncaught", &fn) && fn.isObject() &&
          JS_CallFunctionValue(cx, mrtObj, fn, args, &rval)) {
        return;
      }
    }
    JS_ClearPendingException(cx);
  }
  ConsoleReport(cx, aWhat, aExn);
}

// The pending exception, thrown by a callback the C++ layer called (`aWhere`: the callback, at whose
// realm's window it is reported; null: the current window), reported as ReportExceptionAt does and
// cleared. `aWhat` is the console line's lead ("uncaught exception in a MutationObserver callback:").
static void ReportPendingException(JSContext* cx, const std::string& aWhat, JS::HandleObject aWhere = nullptr) {
  JS::ExceptionStack exnStack(cx);
  if (!JS::StealPendingExceptionStack(cx, &exnStack)) {
    JS_ClearPendingException(cx);
    return;
  }
  JS::RootedValue exn(cx, exnStack.exception());
  JS::RootedObject stack(cx, exnStack.stack());
  ReportExceptionAt(cx, aWhere, exn, stack, aWhat, !stack);
}

// An exception from a reaction or a custom element constructor goes to the window of the callback's
// realm (`aCallback`; null: the current window) and not to the caller, as Gecko reports it
// (CallbackObject, AutoEntryScript::ReportException).
static void ReportCustomElementException(JSContext* cx, const char* aWhere, JS::HandleObject aCallback = nullptr) {
  ReportPendingException(cx, std::string("uncaught exception in a custom element ") + aWhere + ":", aCallback);
}

static void InvokeBackupQueue(JSContext* cx);

// BackupQueueMicroTask: the backup element queue is run as a microtask.
static bool BackupQueueMicroTask_Run(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  InvokeBackupQueue(cx);
  tJs->ce.mIsBackupQueueProcessing = false;
  args.rval().setUndefined();
  return true;
}

static void DispatchBackupQueueMicroTask(JSContext* cx) {
  tJs->ce.mIsBackupQueueProcessing = true;
  JS::RootedObject promise(cx, JS::CallOriginalPromiseResolve(cx, JS::UndefinedHandleValue));
  JSFunction* fun = JS_NewFunction(cx, BackupQueueMicroTask_Run, 1, 0, "BackupQueueMicroTask");
  JS::RootedObject run(cx, fun ? JS_GetFunctionObject(fun) : nullptr);
  if (!promise || !run || !JS::AddPromiseReactions(cx, promise, run, run)) {
    // no microtask (out of memory): run the queue now rather than never
    JS_ClearPendingException(cx);
    InvokeBackupQueue(cx);
    tJs->ce.mIsBackupQueueProcessing = false;
  }
}

static void CreateAndPushElementQueue() {
  CustomElements& ce = tJs->ce;
  ce.mReactionsStack.emplace_back();
  ce.mIsElementQueuePushedForCurrentRecursionDepth = true;
}

// CustomElementReactionsStack::Enqueue: the reaction to the element's queue, the element to the
// current element queue, or to the backup queue when no [CEReactions] method is running.
static void Enqueue(uint32_t aElement, CustomElementReaction aReaction) {
  CustomElements& ce = tJs->ce;
  if (ce.mRecursionDepth) {
    if (!ce.mIsElementQueuePushedForCurrentRecursionDepth) CreateAndPushElementQueue();
    ce.mReactionsStack.back().push_back(aElement);
    ce.mReactionQueue[aElement].push_back(std::move(aReaction));
    return;
  }
  ce.mBackupQueue.push_back(aElement);
  ce.mReactionQueue[aElement].push_back(std::move(aReaction));
  if (ce.mIsBackupQueueProcessing) return;
  DispatchBackupQueueMicroTask(tJs->cx);
}

static void EnqueueUpgradeReaction(uint32_t aElement, CustomElementDefinition* aDefinition) {
  Enqueue(aElement, CustomElementReaction{aDefinition, true, ElementCallbackType::eConnected, {}});
}

static JSObject* CallbackOf(CustomElementDefinition* aDefinition, ElementCallbackType aType) {
  switch (aType) {
    case ElementCallbackType::eConnected: return aDefinition->mConnectedCallback;
    case ElementCallbackType::eDisconnected: return aDefinition->mDisconnectedCallback;
    case ElementCallbackType::eAdopted: return aDefinition->mAdoptedCallback;
    case ElementCallbackType::eAttributeChanged: return aDefinition->mAttributeChangedCallback;
    case ElementCallbackType::eConnectedMove: return aDefinition->mConnectedMoveCallback;
    case ElementCallbackType::eFormAssociated: return aDefinition->mFormAssociatedCallback;
    case ElementCallbackType::eFormDisabled: return aDefinition->mFormDisabledCallback;
    case ElementCallbackType::eFormReset: return aDefinition->mFormResetCallback;
    case ElementCallbackType::eFormStateRestore: return aDefinition->mFormStateRestoreCallback;
  }
  return nullptr;
}

// CustomElementRegistry::EnqueueLifecycleCallback. For attributeChangedCallback the caller checks
// the observed attributes.
static void EnqueueLifecycleCallback(ElementCallbackType aType, uint32_t aCustomElement, LifecycleCallbackArgs aArgs,
                                     CustomElementDefinition* aDefinition = nullptr) {
  CustomElementDefinition* definition = aDefinition;
  if (!definition) {
    definition = GetCustomElementDefinition(aCustomElement);
    if (!definition || definition->mLocalName != LocalName(aCustomElement)) return;
  }
  if (!CallbackOf(definition, aType)) return;
  Enqueue(aCustomElement, CustomElementReaction{definition, false, aType, std::move(aArgs)});
}

// nsContentUtils::TryToUpgradeElement: an undefined element that became connected. Gecko also
// registers it as a candidate for a later define; the mini runtime finds those by walking the
// document when the name is defined (UpgradeCandidates).
static void TryToUpgradeElement(uint32_t aElement) {
  if (CustomElementDefinition* definition = LookupCustomElementDefinitionFor(aElement)) {
    EnqueueUpgradeReaction(aElement, definition);
  }
}

// Element::BindToTree's custom element step for each element of a subtree that became connected,
// in tree order: connectedCallback for a custom element, an upgrade try for an undefined one.
static void EnqueueConnectedReactions(uint32_t aRoot) {
  if (!tJs->ce.mDefinitionCount) return;  // no custom element can exist and none can upgrade
  for (uint32_t n = aRoot; n; n = NextInSubtree(n, aRoot)) {
    int32_t state = mrt_dom_ce_state(tJs->host, n);
    if (state == CE_CUSTOM) {
      EnqueueLifecycleCallback(ElementCallbackType::eConnected, n, {});
    } else if (state == CE_UNDEFINED) {
      TryToUpgradeElement(n);
    }
  }
}

// Element::UnbindFromTree's: disconnectedCallback for each custom element of a subtree that was
// connected, in tree order.
static void EnqueueDisconnectedReactions(uint32_t aRoot) {
  if (!tJs->ce.mDefinitionCount) return;
  for (uint32_t n = aRoot; n; n = NextInSubtree(n, aRoot)) {
    if (mrt_dom_ce_state(tJs->host, n) == CE_CUSTOM) {
      EnqueueLifecycleCallback(ElementCallbackType::eDisconnected, n, {});
    }
  }
}

// ---- form-associated custom elements (HTMLElement::UpdateFormOwner, UpdateDisabledState) ----
//
// Gecko's controls keep their form owner and fieldset and are told of each change. Here both are
// worked out from the tree when asked (mrt_dom_form_owner, mrt_dom_control_disabled), so the
// callbacks come from comparing them with what the element was last told, after each change that
// can alter them: the functions below, called by the insertions, removals and attribute writes.

// Tells one custom control its form owner and disabled state when they changed.
static void UpdateCustomControl(uint32_t aElement) {
  auto it = tJs->ce.mControls.find(aElement);
  if (it == tJs->ce.mControls.end()) return;
  LifecycleCallbackArgs args;
  uint32_t form = mrt_dom_form_owner(tJs->host, aElement);
  if (form != it->second.mForm) {
    it->second.mForm = args.mForm = form;
    EnqueueLifecycleCallback(ElementCallbackType::eFormAssociated, aElement, args);
  }
  bool disabled = mrt_dom_control_disabled(tJs->host, aElement);
  if (disabled != it->second.mDisabled) {
    it->second.mDisabled = args.mDisabled = disabled;
    EnqueueLifecycleCallback(ElementCallbackType::eFormDisabled, aElement, args);
  }
}

// The value of the element's attribute `aName` in no namespace, the only one that means anything to an
// element (Gecko's GetAttr(nsAtom*)).
static std::optional<std::string> AttrOf(uint32_t aElement, const char* aName) {
  const char* s;
  size_t len;
  if (!mrt_dom_get_attr_ns(tJs->host, aElement, "", 0, aName, strlen(aName), &s, &len)) return std::nullopt;
  return std::string(s, len);
}

static bool IsHTMLElementNamed(uint32_t aNode, std::string_view aName) {
  const char* s;
  size_t len;
  return mrt_dom_kind(tJs->host, aNode) == KIND_ELEMENT && mrt_dom_name(tJs->host, aNode, &s, &len) == NS_HTML &&
         std::string_view(s, len) == aName;
}

// The custom controls a `form` attribute gives their owner: an element that gets, loses or carries
// an id can change it from anywhere in the tree.
static void UpdateCustomControlsByFormAttribute() {
  std::vector<uint32_t> named;
  for (auto& [n, control] : tJs->ce.mControls) {
    if (AttrOf(n, "form")) named.push_back(n);
  }
  for (uint32_t n : named) UpdateCustomControl(n);
}

// After the subtree `aRoot` was inserted into or removed from `aParent`.
static void UpdateCustomControlsMoved(uint32_t aRoot, uint32_t aParent) {
  auto& controls = tJs->ce.mControls;
  if (controls.empty()) return;
  std::unordered_set<std::string> ids;
  for (auto& [n, control] : controls) {
    if (std::optional<std::string> id = AttrOf(n, "form")) ids.insert(std::move(*id));
  }
  bool named = false;
  for (uint32_t n = aRoot; n; n = NextInSubtree(n, aRoot)) {
    if (mrt_dom_kind(tJs->host, n) != KIND_ELEMENT) continue;
    UpdateCustomControl(n);
    if (!ids.empty() && !named) {
      std::optional<std::string> id = AttrOf(n, "id");
      named = id && ids.count(*id);
    }
  }
  if (named) UpdateCustomControlsByFormAttribute();
  // (another first legend: HTMLFieldSetElement::NotifyElementsForFirstLegendChange)
  if (IsHTMLElementNamed(aRoot, "legend") && IsHTMLElementNamed(aParent, "fieldset")) {
    for (uint32_t n = aParent; n; n = NextInTree(n, aParent)) UpdateCustomControl(n);
  }
}

// After attribute `aName` (no namespace) of `aElement` changed.
static void UpdateCustomControlsForAttr(uint32_t aElement, const std::string& aName) {
  if (tJs->ce.mControls.empty()) return;
  if (aName == "id") {
    UpdateCustomControlsByFormAttribute();
  } else if (aName == "form") {
    UpdateCustomControl(aElement);
  } else if (aName == "disabled") {
    if (IsHTMLElementNamed(aElement, "fieldset")) {
      for (uint32_t n = aElement; n; n = NextInTree(n, aElement)) UpdateCustomControl(n);
    } else {
      UpdateCustomControl(aElement);
    }
  }
}

static bool IsAutocompleteOff(uint32_t aElement) {
  std::string v = AttrOf(aElement, "autocomplete").value_or("");
  return v.size() == 3 && strcasecmp(v.c_str(), "off") == 0;
}

// Whether `aNode` is in the tree of a window's document itself, not in a shadow tree or a template
// (Gecko's GetUncomposedDoc): that document, or 0.
static uint32_t UncomposedDocument(uint32_t aNode) {
  uint32_t root = aNode;
  while (uint32_t p = mrt_dom_link(tJs->host, root, LINK_PARENT)) root = p;
  return root == mrt_dom_node_document(tJs->host, aNode) && WindowGlobalForDoc(root) ? root : 0;
}

// Gives an element the parser put into a window's document the key its state is kept under while the
// document is left (nsContentUtils::GenerateStateKey): true when it has one now. For any but a control
// or a frame element, nothing.
//
// Gecko's parts: a control's type, then the number of its form in the document, its place among the
// form's controls and the form's name, or without a form its number among the document's controls and
// its name. Its place counts the parser's controls only, where Gecko's counts script's too. A frame
// element has its number among the parser's, as a docshell its child offset.
static bool AddStateKey(uint32_t aElement, uint32_t aDocument, CustomElements::StateKeyNumbers& aNumbers) {
  auto& ce = tJs->ce;
  const char* s;
  size_t len;
  if (mrt_dom_kind(tJs->host, aElement) != KIND_ELEMENT || mrt_dom_name(tJs->host, aElement, &s, &len) != NS_HTML) return false;
  std::string_view tag(s, len);
  bool frame = tag == "iframe" || tag == "frame";
  if (!frame && tag != "input" && tag != "select" && tag != "textarea" && tag != "button") return false;
  if (ce.mKeyed.count(aElement) || UncomposedDocument(aElement) != aDocument) return false;
  if (frame) {
    ce.mKeyed[aElement] = {aDocument, "=frame>" + std::to_string(aNumbers.mFrames++)};
    return true;
  }
  std::string key = "=" + std::string(tag);
  uint32_t flags = 0;
  if (tag == "input") {
    std::string type = AttrOf(aElement, "type").value_or("");
    for (char& c : type)
      if (c >= 'A' && c <= 'Z') c += 'a' - 'A';
    if (type == "password") flags = KEYED_WAS_PASSWORD;
    key += ":" + type;
  }
  uint32_t number = aNumbers.mControls++;
  if (uint32_t form = mrt_dom_form_owner(tJs->host, aElement)) {
    auto entry = aNumbers.mForms.try_emplace(form, uint32_t(aNumbers.mForms.size()), 0).first;
    uint32_t place = entry->second.second++;
    if (IsAutocompleteOff(form)) return false;
    key += ">f" + std::to_string(entry->second.first) + ">" + std::to_string(place) + ">" + AttrOf(form, "name").value_or("");
  } else {
    key += ">d" + std::to_string(number) + ">" + AttrOf(aElement, "name").value_or("");
  }
  if (IsAutocompleteOff(aElement)) return false;
  ce.mKeyed[aElement] = {aDocument, std::move(key), flags};
  return true;
}

// The keys of a frame's document, parsed in one go: its controls, frame elements and custom elements,
// before its scripts run.
static void AddStateKeysOfFrame(uint32_t aDocument) {
  auto& ce = tJs->ce;
  // (those of documents that no window has any more)
  std::erase_if(ce.mKeyed, [](auto& e) { return !WindowGlobalForDoc(e.second.mDocument); });
  if (aDocument == 1) return;
  decltype(ce.mPageNumbers) numbers;
  uint32_t custom = 0;
  for (uint32_t n = aDocument; n; n = NextInTree(n, aDocument)) {
    if (mrt_dom_ce_state(tJs->host, n) == CE_UNDEFINED) ce.mParserElements.emplace(n, custom++);
    AddStateKey(n, aDocument, numbers);
  }
}

// The key a custom control's state is kept under, "" for none.
//
// Gecko's has the control's and its form's numbers in the document; the element's number among the
// parser's custom elements stands for both, as it is the same each time the document is loaded.
static std::string StateKeyOf(uint32_t aElement) {
  auto number = tJs->ce.mParserElements.find(aElement);
  if (number == tJs->ce.mParserElements.end()) return "";
  uint32_t form = mrt_dom_form_owner(tJs->host, aElement);
  if (!UncomposedDocument(aElement) || IsAutocompleteOff(aElement) || (form && IsAutocompleteOff(form))) return "";
  return std::to_string(number->second) + ">" + LocalName(aElement) + ">" + (form ? "f" + AttrOf(form, "name").value_or("") : "d") + ">" +
         AttrOf(aElement, "name").value_or("");
}

static void CallWindowHook(JSContext* cx, JS::HandleObject global, const char* name, const JS::HandleValueArray& args);

// Tells bridge.js that `aElement`, with the key `aKey`, can be given the state kept under it (its
// window's __mrt[aHook]; no such function without kept states).
static void CallRestored(const char* aHook, uint32_t aElement, const std::string& aKey) {
  JSContext* cx = tJs->cx;
  JS::RootedObject global(cx, WindowGlobalForDoc(mrt_dom_node_document(tJs->host, aElement)));
  JS::RootedValueArray<2> args(cx);
  if (global && Wrap(cx, aElement, args[0]) && NewString(cx, aKey.data(), aKey.size(), args[1])) {
    CallWindowHook(cx, global, aHook, args);
  }
}

// Gives the page's controls their states back, those that the parser is done with: a select or a
// textarea waits for its end tag (DoneAddingChildren), so not one with `aLast`, the node the parser
// inserted last, in it (0 once the document is parsed).
static void RestoreParsedControls(uint32_t aLast) {
  std::vector<uint32_t> list = std::move(tJs->ce.mToRestore);
  tJs->ce.mToRestore.clear();
  for (uint32_t n : list) {
    bool open = false;
    for (uint32_t p = aLast; p && !open; p = mrt_dom_link(tJs->host, p, LINK_PARENT)) open = p == n && !IsHTMLElementNamed(n, "input") && !IsHTMLElementNamed(n, "button");
    if (open) {
      tJs->ce.mToRestore.push_back(n);
      continue;
    }
    auto keyed = tJs->ce.mKeyed.find(n);
    if (keyed != tJs->ce.mKeyed.end()) CallRestored("nativeRestored", n, std::string(keyed->second.mStateKey));
  }
}

// `aElement` became custom: a form control from now on, when its definition says so. In a document
// that came back with its controls' states, bridge.js then looks for this one's (__mrt.controlRestored).
static void BecomeCustomControl(uint32_t aElement, CustomElementDefinition* aDefinition) {
  if (!aDefinition->mFormAssociated || aDefinition->mLocalName != aDefinition->mType) return;
  mrt_dom_set_form_state(tJs->host, aElement, FORM_CUSTOM_CONTROL, FORM_CUSTOM_CONTROL);
  tJs->ce.mControls[aElement] = {};
  UpdateCustomControl(aElement);
  std::string key = StateKeyOf(aElement);
  if (key.empty()) return;
  tJs->ce.mControls[aElement].mStateKey = key;
  if (!tJs->ce.mRestoresStates) return;
  CallRestored("controlRestored", aElement, key);
}

// Element::SetAttrAndNotify and UnsetAttr's step: attributeChangedCallback for an observed
// attribute of a custom element. Gecko enqueues it even when the value did not change.
// Then AfterSetAttr's, for the custom controls that follow the attribute.
static void EnqueueAttributeChanged(uint32_t aElement, const std::string& aNamespace, const std::string& aName,
                                    std::optional<std::string> aOldValue, std::optional<std::string> aNewValue) {
  if (mrt_dom_ce_state(tJs->host, aElement) == CE_CUSTOM) {
    CustomElementDefinition* definition = GetCustomElementDefinition(aElement);
    if (definition && definition->IsInObservedAttributeList(aName)) {
      EnqueueLifecycleCallback(ElementCallbackType::eAttributeChanged, aElement,
                               LifecycleCallbackArgs{aName, std::move(aOldValue), std::move(aNewValue), aNamespace}, definition);
    }
  }
  if (!aNamespace.empty()) return;
  UpdateCustomControlsForAttr(aElement, aName);
  // what its kept state depends on (HTMLInputElement::BeforeSetAttr and HandleTypeChange)
  bool disabled = aName == "disabled";
  if (disabled || aName == "type") {
    auto keyed = tJs->ce.mKeyed.find(aElement);
    if (keyed == tJs->ce.mKeyed.end()) return;
    if (disabled) keyed->second.mFlags |= KEYED_DISABLED_CHANGED;
    else if (strcasecmp(AttrOf(aElement, "type").value_or("").c_str(), "password") == 0) keyed->second.mFlags |= KEYED_WAS_PASSWORD;
  }
}

// Elements made by fragment parsing or cloning whose name is defined get an upgrade reaction, as
// Gecko's non-synchronous element creation gives them (NewXULOrHTMLElement step 5.2).
static void EnqueueUpgradesForNewSubtree(uint32_t aRoot) {
  if (!tJs->ce.mDefinitionCount) return;
  for (uint32_t n = aRoot; n; n = NextInSubtree(n, aRoot)) {
    if (mrt_dom_ce_state(tJs->host, n) != CE_UNDEFINED) continue;
    if (CustomElementDefinition* definition = LookupCustomElementDefinitionFor(n)) {
      EnqueueUpgradeReaction(n, definition);
    }
  }
}

// The element's lifecycle callback, called with the element as `this` (CustomElementCallback::Call).
static bool CallCustomElementCallback(JSContext* cx, uint32_t aElement, const CustomElementReaction& aReaction) {
  JS::RootedObject func(cx, CallbackOf(aReaction.mDefinition, aReaction.mType));
  if (!func || IsBlockedCallback(cx, func)) return true;
  JS::RootedValue thisv(cx), rval(cx);
  if (!Wrap(cx, aElement, &thisv)) return false;
  JS::RootedValueArray<4> argv(cx);
  size_t argc = 0;
  if (aReaction.mType == ElementCallbackType::eAttributeChanged) {
    const LifecycleCallbackArgs& a = aReaction.mArgs;
    if (!NewString(cx, a.mName.data(), a.mName.size(), argv[0])) return false;
    if (a.mOldValue) {
      if (!NewString(cx, a.mOldValue->data(), a.mOldValue->size(), argv[1])) return false;
    } else {
      argv[1].setNull();
    }
    if (a.mNewValue) {
      if (!NewString(cx, a.mNewValue->data(), a.mNewValue->size(), argv[2])) return false;
    } else {
      argv[2].setNull();
    }
    if (a.mNamespace.empty()) argv[3].setNull();
    else if (!NewString(cx, a.mNamespace.data(), a.mNamespace.size(), argv[3])) return false;
    argc = 4;
  } else if (aReaction.mType == ElementCallbackType::eFormAssociated) {
    if (!aReaction.mArgs.mForm) argv[0].setNull();
    else if (!Wrap(cx, aReaction.mArgs.mForm, argv[0])) return false;
    argc = 1;
  } else if (aReaction.mType == ElementCallbackType::eFormDisabled) {
    argv[0].setBoolean(aReaction.mArgs.mDisabled);
    argc = 1;
  } else if (aReaction.mType == ElementCallbackType::eFormStateRestore) {
    argv[0].set(aReaction.mArgs.mState->get());
    if (!NewString(cx, "restore", 7, argv[1])) return false;
    argc = 2;
  }
  JS::RootedValue fval(cx, JS::ObjectValue(*func));
  return JS::Call(cx, thisv, fval, JS::HandleValueArray::subarray(argv, 0, argc), &rval);
}

// DoUpgrade (CustomElementRegistry.cpp): run the constructor on an element being upgraded.
static bool DoUpgrade(JSContext* cx, uint32_t aElement, CustomElementDefinition* aDefinition) {
  // 9.1 (disable shadow with a shadow root already attached) needs shadow roots: not yet.
  mrt_dom_set_ce_state(tJs->host, aElement, CE_PRECUSTOMIZED);
  JS::RootedValue constructor(cx, JS::ObjectValue(*aDefinition->mConstructor));
  JS::RootedObject constructResult(cx);
  if (!JS::Construct(cx, constructor, JS::HandleValueArray::empty(), &constructResult)) return false;
  JS::RootedValue result(cx, JS::ObjectValue(*constructResult));
  if (NodeOf(result) != aElement) {
    ThrowTypeError(cx, "Custom element constructor returned a wrong element");
    return false;
  }
  return true;
}

// CustomElementRegistry::Upgrade (https://html.spec.whatwg.org/#concept-upgrade-an-element).
static bool Upgrade(JSContext* cx, uint32_t aElement, CustomElementDefinition* aDefinition) {
  CustomElements& ce = tJs->ce;
  // 1. Only an undefined element.
  if (mrt_dom_ce_state(tJs->host, aElement) != CE_UNDEFINED) return true;
  // (a blocked window's constructor does not run: the element stays undefined)
  if (IsBlockedCallback(cx, aDefinition->mConstructor)) return true;
  // 2-3. The definition, and "failed" until the constructor succeeds.
  ce.mElementDefinition[aElement] = aDefinition;
  mrt_dom_set_ce_state(tJs->host, aElement, CE_FAILED);
  // 4. attributeChangedCallback for each observed attribute it already has, in order.
  if (!aDefinition->mObservedAttributes.empty()) {
    const char* s;
    size_t len;
    mrt_dom_attr_names(tJs->host, aElement, &s, &len);
    std::string names(s, len);
    size_t start = 0;
    while (start < names.size()) {
      size_t end = names.find('\n', start);
      if (end == std::string::npos) end = names.size();
      std::string name = names.substr(start, end - start);
      start = end + 1;
      if (name.empty() || !aDefinition->IsInObservedAttributeList(name)) continue;
      const char* v;
      size_t vlen;
      if (!mrt_dom_get_attr(tJs->host, aElement, name.data(), name.size(), &v, &vlen)) continue;
      EnqueueLifecycleCallback(ElementCallbackType::eAttributeChanged, aElement,
                               LifecycleCallbackArgs{name, std::nullopt, std::string(v, vlen)}, aDefinition);
    }
  }
  // 5. connectedCallback if it is connected.
  if (IsConnected(aElement)) EnqueueLifecycleCallback(ElementCallbackType::eConnected, aElement, {}, aDefinition);
  // 6-9. On the construction stack while its constructor runs (AutoConstructionStackEntry).
  aDefinition->mConstructionStack.push_back(aElement);
  bool ok = DoUpgrade(cx, aElement, aDefinition);
  aDefinition->mConstructionStack.pop_back();
  if (!ok) {
    // failed, without its definition, its reaction queue emptied (Gecko's addition to the spec)
    mrt_dom_set_ce_state(tJs->host, aElement, CE_FAILED);
    ce.mElementDefinition.erase(aElement);
    ce.mReactionQueue.erase(aElement);
    return false;
  }
  // 11. Custom (and :defined).
  mrt_dom_set_ce_state(tJs->host, aElement, CE_CUSTOM);
  // 10. (for a form-associated one: its form owner and disabled state)
  BecomeCustomControl(aElement, aDefinition);
  return true;
}

// CustomElementReactionsStack::InvokeReactions. `aQueue` is fetched again after every reaction,
// because reactions can push queues of their own (and so move the stack's storage).
template <typename QueueOf>
static void InvokeReactions(JSContext* cx, QueueOf aQueue) {
  CustomElements& ce = tJs->ce;
  for (size_t i = 0; i < aQueue().size(); ++i) {
    uint32_t element = aQueue()[i];
    for (size_t j = 0;; ++j) {
      auto it = ce.mReactionQueue.find(element);
      if (it == ce.mReactionQueue.end() || j >= it->second.size()) break;
      // taken out of the queue first: a reaction can run this function again for the element
      CustomElementReaction reaction = std::move(it->second[j]);
      it->second[j].mDefinition = nullptr;
      if (!reaction.mDefinition) continue;
      bool ok = reaction.mIsUpgrade ? Upgrade(cx, element, reaction.mDefinition)
                                    : CallCustomElementCallback(cx, element, reaction);
      if (!ok) {
        // a callback's at its realm's window (CallbackFunction's eReportExceptions); an upgrade's at
        // the current one (InvokeReactions' AutoEntryScript)
        JS::RootedObject callback(cx, reaction.mIsUpgrade ? nullptr : CallbackOf(reaction.mDefinition, reaction.mType));
        ReportCustomElementException(cx, reaction.mIsUpgrade ? "upgrade" : "callback", callback);
      }
    }
    ce.mReactionQueue.erase(element);
  }
  aQueue().clear();
}

static void InvokeBackupQueue(JSContext* cx) {
  if (!tJs->ce.mBackupQueue.empty()) {
    InvokeReactions(cx, [] () -> std::vector<uint32_t>& { return tJs->ce.mBackupQueue; });
  }
}

static void PopAndInvokeElementQueue(JSContext* cx) {
  CustomElements& ce = tJs->ce;
  size_t lastIndex = ce.mReactionsStack.size() - 1;
  if (!ce.mReactionsStack[lastIndex].empty()) {
    InvokeReactions(cx, [lastIndex] () -> std::vector<uint32_t>& { return tJs->ce.mReactionsStack[lastIndex]; });
  }
  ce.mReactionsStack.pop_back();
  ce.mIsElementQueuePushedForCurrentRecursionDepth = false;
}

static bool DoCustomElementCreate(JSContext* cx, CustomElementDefinition* aDefinition, JS::MutableHandleValue rval);

// [CEReactions] (CustomElementReactionsStack::EnterCEReactions and LeaveCEReactions): a native
// that can enqueue reactions runs them before it returns. Inactive inside a bridge.js method made
// of several changes (__mrtCEReactions), whose own scope runs them once at its end.
static void FireFramesRemoved(JSContext* cx);

class AutoCEReaction {
 public:
  explicit AutoCEReaction(JSContext* cx) : mCx(cx), mActive(!tJs->ce.mInCompoundMethod) {
    if (!mActive) return;
    CustomElements& ce = tJs->ce;
    mWasElementQueuePushed = ce.mIsElementQueuePushedForCurrentRecursionDepth;
    ce.mRecursionDepth++;
    ce.mIsElementQueuePushedForCurrentRecursionDepth = false;
  }
  ~AutoCEReaction() {
    if (!mActive) return;
    CustomElements& ce = tJs->ce;
    if (tJs->framesRemoved) {
      JS::AutoSaveExceptionState saved(mCx);
      FireFramesRemoved(mCx);
    }
    if (ce.mIsElementQueuePushedForCurrentRecursionDepth) {
      JS::AutoSaveExceptionState saved(mCx);  // the native's own exception survives the reactions
      PopAndInvokeElementQueue(mCx);
    }
    ce.mRecursionDepth--;
    ce.mIsElementQueuePushedForCurrentRecursionDepth = mWasElementQueuePushed;
  }

 private:
  JSContext* mCx;
  bool mActive;
  bool mWasElementQueuePushed = false;
};

// ---- Node ----

// MRT_LOOP_TRACE: the time of each native the page calls, the outermost only (a native that calls a
// script that calls another counts both in the first), for realsite's long-task lines
// (mrt_js_take_native_times, task 9caa0). Off, a native pays one load and a branch.
struct NativeStat {
  const char* mName;
  uint64_t mCalls = 0;
  uint64_t mNs = 0;
  NativeStat* mNext = nullptr;
};
static NativeStat* sNativeStats = nullptr;
static bool sNativeTiming = getenv("MRT_LOOP_TRACE") != nullptr;
// (the page's thread only, the one that takes the times: workers run the same natives on threads of
// their own)
static pthread_t sNativeThread;
static bool sNativeThreadKnown = false;
static thread_local int sNativeDepth = 0;
struct NativeStatList {
  explicit NativeStatList(NativeStat* aStat) {
    aStat->mNext = sNativeStats;
    sNativeStats = aStat;
  }
};
static uint64_t NativeNowNs() {
  timespec ts;
  clock_gettime(CLOCK_MONOTONIC, &ts);
  return uint64_t(ts.tv_sec) * 1000000000 + ts.tv_nsec;
}
struct NativeTimer {
  NativeStat* mStat;
  uint64_t mStart = 0;
  bool mOutermost = false;
  explicit NativeTimer(NativeStat* aStat) : mStat(aStat) {
    if (sNativeTiming && sNativeDepth++ == 0 && sNativeThreadKnown && pthread_equal(pthread_self(), sNativeThread)) {
      mOutermost = true;
      mStart = NativeNowNs();
    }
  }
  ~NativeTimer() {
    if (!sNativeTiming) return;
    sNativeDepth--;
    if (mOutermost) {
      mStat->mCalls++;
      mStat->mNs += NativeNowNs() - mStart;
    }
  }
};
#define NATIVE_TIMED(name)                                 \
  static NativeStat name##_stat{#name};                    \
  static NativeStatList name##_listed(&name##_stat);       \
  NativeTimer name##_timer(&name##_stat)
#define NATIVE(name)                                               \
  static bool name##_body(JSContext* cx, unsigned argc, JS::Value* vp); \
  static bool name(JSContext* cx, unsigned argc, JS::Value* vp) {  \
    NATIVE_TIMED(name);                                            \
    return name##_body(cx, argc, vp);                              \
  }                                                                \
  static bool name##_body(JSContext* cx, unsigned argc, JS::Value* vp)

// The natives timed since the last call, the costliest first, as "name calls ms" lines (at most `max`),
// with "natives calls ms" for all of them first; the counts start again. Empty when not timing.
extern "C" size_t mrt_js_take_native_times(char* aOut, size_t aLen, size_t aMax) {
  if (!sNativeThreadKnown) {
    sNativeThread = pthread_self();
    sNativeThreadKnown = true;
  }
  std::vector<NativeStat*> stats;
  uint64_t calls = 0, ns = 0;
  for (NativeStat* s = sNativeStats; s; s = s->mNext) {
    if (!s->mCalls) continue;
    stats.push_back(s);
    calls += s->mCalls;
    ns += s->mNs;
  }
  std::sort(stats.begin(), stats.end(), [](NativeStat* a, NativeStat* b) { return a->mNs > b->mNs; });
  std::string out;
  char line[160];
  snprintf(line, sizeof line, "natives %llu %.1f", (unsigned long long)calls, ns / 1e6);
  out += line;
  for (size_t i = 0; i < stats.size() && i < aMax; i++) {
    snprintf(line, sizeof line, "\n%s %llu %.1f", stats[i]->mName, (unsigned long long)stats[i]->mCalls, stats[i]->mNs / 1e6);
    out += line;
  }
  for (NativeStat* s : stats) s->mCalls = s->mNs = 0;
  size_t n = std::min(out.size(), aLen);
  memcpy(aOut, out.data(), n);
  return n;
}
#define THIS_NODE                              \
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp); \
  uint32_t self;                               \
  if (!ThisNode(cx, args, &self)) return false

static bool Link(JSContext* cx, unsigned argc, JS::Value* vp, int which, bool elements_only) {
  THIS_NODE;
  uint32_t id = mrt_dom_link(tJs->host, self, which);
  if (elements_only) {
    // nextElementSibling and friends: skip to the next element in the same direction
    int step = which == 1 ? 3 : which == 2 ? 4 : which;
    while (id && mrt_dom_kind(tJs->host, id) != KIND_ELEMENT) id = mrt_dom_link(tJs->host, id, step);
  }
  return Wrap(cx, id, args.rval());
}

NATIVE(Node_parentNode) { return Link(cx, argc, vp, 0, false); }
NATIVE(Node_firstChild) { return Link(cx, argc, vp, 1, false); }
NATIVE(Node_lastChild) { return Link(cx, argc, vp, 2, false); }
NATIVE(Node_nextSibling) { return Link(cx, argc, vp, 3, false); }
NATIVE(Node_previousSibling) { return Link(cx, argc, vp, 4, false); }
NATIVE(Node_parentElement) {
  THIS_NODE;
  uint32_t p = mrt_dom_link(tJs->host, self, 0);
  return Wrap(cx, p && mrt_dom_kind(tJs->host, p) == KIND_ELEMENT ? p : 0, args.rval());
}
NATIVE(Element_firstElementChild) { return Link(cx, argc, vp, 1, true); }
NATIVE(Element_lastElementChild) { return Link(cx, argc, vp, 2, true); }
NATIVE(Element_nextElementSibling) { return Link(cx, argc, vp, 3, true); }
NATIVE(Element_previousElementSibling) { return Link(cx, argc, vp, 4, true); }

// Node.nodeType: by the arena kind, a CDATASection's and a ProcessingInstruction's by their mark.
static int NodeTypeOf(uint32_t id) {
  static const int kTypes[] = {9, 1, 3, 8, 10, 11, 11};
  int kind = mrt_dom_kind(tJs->host, id);
  if ((kind == KIND_TEXT || kind == KIND_COMMENT) && (mrt_dom_node_flags(tJs->host, id) & (kind == KIND_TEXT ? TEXT_CDATA : COMMENT_PI))) {
    return kind == KIND_TEXT ? 4 : 7;
  }
  return kTypes[kind];
}
NATIVE(Node_nodeType) {
  THIS_NODE;
  args.rval().setInt32(NodeTypeOf(self));
  return true;
}

// Whether document `doc` is an HTML document (DOM #html-document), not an XML one.
static bool IsHTMLDocument(uint32_t doc) { return !(mrt_dom_node_flags(tJs->host, doc) & DOC_XML); }

// nodeName and tagName: the qualified name, uppercased for an HTML element in an HTML document
// (Element::NodeName); a ProcessingInstruction's target, a doctype's name.
static bool NodeName(JSContext* cx, JS::CallArgs& args, uint32_t self) {
  switch (NodeTypeOf(self)) {
    case 9: return NewString(cx, "#document", 9, args.rval());
    case 3: return NewString(cx, "#text", 5, args.rval());
    case 4: return NewString(cx, "#cdata-section", 14, args.rval());
    case 11: return NewString(cx, "#document-fragment", 18, args.rval());
    case 8: return NewString(cx, "#comment", 8, args.rval());
    case 7:
    case 10: {
      const char* s;
      size_t len;
      mrt_dom_name(tJs->host, self, &s, &len);
      return NewString(cx, s, len, args.rval());
    }
    case KIND_FRAGMENT:
    case KIND_SHADOW_ROOT: return NewString(cx, "#document-fragment", 18, args.rval());
    default: break;
  }
  const char* s;
  size_t len;
  int32_t ns = mrt_dom_name(tJs->host, self, &s, &len);
  std::string name(s, len);
  if (mrt_dom_element_part(tJs->host, self, 2, &s, &len)) name.assign(s, len);
  if (ns == NS_HTML && IsHTMLDocument(mrt_dom_node_document(tJs->host, self))) {
    for (char& c : name) {
      if (c >= 'a' && c <= 'z') c -= 32;
    }
  }
  return NewString(cx, name.data(), name.size(), args.rval());
}
NATIVE(Node_nodeName) {
  THIS_NODE;
  return NodeName(cx, args, self);
}

NATIVE(Node_textContent) {
  THIS_NODE;
  int kind = mrt_dom_kind(tJs->host, self);
  if (kind == KIND_DOCUMENT || kind == KIND_DOCTYPE) {
    args.rval().setNull();
    return true;
  }
  const char* s;
  size_t len;
  mrt_dom_text_content(tJs->host, self, &s, &len);
  return NewString(cx, s, len, args.rval());
}
static void SetTextContent(JSContext* cx, uint32_t aNode, const std::string& aValue);
// CharacterData.data's setter: [LegacyNullToEmptyString] DOMString, so null is "" and undefined
// "undefined" (textContent is DOMString?, where both are null).
NATIVE(CharacterData_set_data) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  std::string text;
  if (!args.get(0).isNull() && !ArgDOMString(cx, args.get(0), text)) return false;
  SetTextContent(cx, self, text);
  args.rval().setUndefined();
  return true;
}
// (native_nodes.h: the script children changed steps follow)
static bool Node_set_textContent(JSContext* cx, unsigned argc, JS::Value* vp);
static void ScriptChildrenChanged(JSContext* cx, uint32_t el);
static std::string OwnText(uint32_t element);
static uint32_t TitleElement(uint32_t document);

// childNodes and children: live lists (native_lists.h)
static bool Node_childNodes(JSContext* cx, unsigned argc, JS::Value* vp);
static bool Element_children(JSContext* cx, unsigned argc, JS::Value* vp);
NATIVE(Element_childElementCount) {
  THIS_NODE;
  int32_t n = 0;
  for (uint32_t c = mrt_dom_link(tJs->host, self, 1); c; c = mrt_dom_link(tJs->host, c, 3)) {
    n += mrt_dom_kind(tJs->host, c) == KIND_ELEMENT;
  }
  args.rval().setInt32(n);
  return true;
}

// The node's document (nsINode::OwnerDoc: the document that made it or that it was adopted into);
// a document's own is null.
NATIVE(Node_ownerDocument) {
  THIS_NODE;
  if (mrt_dom_kind(tJs->host, self) == KIND_DOCUMENT) return Wrap(cx, 0, args.rval());
  return Wrap(cx, mrt_dom_node_document(tJs->host, self), args.rval());
}
// isConnected: the node's shadow-including root is a document, any document (nsINode::IsInComposedDoc).
// IsConnected above requires a window: a document made by createHTMLDocument or DOMParser
// has no browsing context, so no custom element registry and no reactions, as in Gecko.
NATIVE(Node_isConnected) {
  THIS_NODE;
  uint32_t root = self;
  while (uint32_t parent = mrt_dom_link(tJs->host, root, LINK_SHADOW_INCLUDING_PARENT)) root = parent;
  args.rval().setBoolean(mrt_dom_kind(tJs->host, root) == KIND_DOCUMENT);
  return true;
}
// getRootNode(options): the root of the node's tree; with `composed`, out of every shadow tree
// through its host (nsINode::GetRootNode).
NATIVE(Node_getRootNode) {
  THIS_NODE;
  bool composed = false;
  if (args.get(0).isObject()) {
    JS::RootedObject opts(cx, &args[0].toObject());
    JS::RootedValue v(cx);
    if (!JS_GetProperty(cx, opts, "composed", &v)) return false;
    composed = JS::ToBoolean(v);
  }
  uint32_t root = self;
  for (;;) {
    while (uint32_t parent = mrt_dom_link(tJs->host, root, LINK_PARENT)) root = parent;
    uint32_t host = composed ? mrt_dom_link(tJs->host, root, LINK_HOST) : 0;
    if (!host) break;
    root = host;
  }
  return Wrap(cx, root, args.rval());
}

// ---- shadow DOM: slot changes (dom/base/ShadowRoot.cpp, dom/html/HTMLSlotElement.cpp) ----
//
// Gecko keeps each slot's assigned nodes up to date on every change and signals a slot whose list
// changed (HTMLSlotElement::EnqueueSlotChangeEvent): a `slotchange` event at it in the mutation
// observer microtask. The mini runtime computes assignment when asked (mrt_dom_link
// LINK_ASSIGNED_SLOT), so it finds the changed slots by comparing the slots of the shadow trees a
// change can touch before and after it: the host's tree when a host's child or its `slot` attribute
// changes, and the containing tree when a slot is inserted, removed or renamed (a walk of the tree's
// slots per change, GAPS B309). `slot.assign()` signals the slots Gecko's HTMLSlotElement::Assign does
// (mrt_dom_slot_assign).

using SlotAssignments = std::vector<std::pair<uint32_t, std::vector<uint32_t>>>;

static bool IsSlot(uint32_t aNode) {
  if (mrt_dom_kind(tJs->host, aNode) != KIND_ELEMENT) return false;
  const char* s;
  size_t len;
  return mrt_dom_name(tJs->host, aNode, &s, &len) == NS_HTML && len == 4 && !memcmp(s, "slot", 4);
}

// The shadow root at the top of the node's tree, or 0.
static uint32_t ContainingShadow(uint32_t aNode) {
  while (uint32_t parent = mrt_dom_link(tJs->host, aNode, LINK_PARENT)) aNode = parent;
  return mrt_dom_kind(tJs->host, aNode) == KIND_SHADOW_ROOT ? aNode : 0;
}

static bool SubtreeHasSlot(uint32_t aRoot) {
  for (uint32_t n = aRoot; n; n = NextInTree(n, aRoot)) {
    if (IsSlot(n)) return true;
  }
  return false;
}

// Each slot of the shadow tree with its assigned nodes.
static SlotAssignments SnapshotSlots(uint32_t aShadowRoot) {
  SlotAssignments out;
  int32_t n = mrt_dom_slots(tJs->host, aShadowRoot);
  for (int32_t i = 0; i < n; i++) out.push_back({mrt_dom_result(tJs->host, i), {}});
  for (auto& [slot, nodes] : out) {
    int32_t m = mrt_dom_assigned_nodes(tJs->host, slot);
    for (int32_t i = 0; i < m; i++) nodes.push_back(mrt_dom_result(tJs->host, i));
  }
  return out;
}

static void SignalSlotChange(JSContext* cx, uint32_t aSlot);

// The shadow trees a change may reassign, with their slots before it; Finish signals the slots
// whose assigned nodes differ after it.
struct SlotChangeWatch {
  std::vector<std::pair<uint32_t, SlotAssignments>> mTrees;
  // slots in a shadow tree whose own children change: one with no assigned nodes shows them as
  // its default content, so it signals a change (DOM #concept-node-insert step 7.4,
  // #concept-node-remove step 13, #concept-node-move steps 11 and 15)
  std::vector<uint32_t> mParentSlots;
  // slots in a shadow tree whose `name` is set or removed, with that name before and whether they
  // had assigned nodes: when the value changes, Gecko takes such a slot out of its tree's slot map
  // and puts it back (HTMLSlotElement's BeforeSetAttr and AfterSetAttr, ShadowRoot::RemoveSlot and
  // AddSlot), which signals it when it had assigned nodes or gets some, even the same ones
  struct RenamedSlot {
    uint32_t mSlot;
    std::optional<std::string> mName;
    bool mHadNodes;
  };
  std::vector<RenamedSlot> mRenamedSlots;
  static std::optional<std::string> SlotName(uint32_t aSlot) {
    const char* s;
    size_t len;
    if (!mrt_dom_get_attr_ns(tJs->host, aSlot, "", 0, "name", 4, &s, &len)) return std::nullopt;
    return std::string(s, len);
  }
  void Watch(uint32_t aShadowRoot) {
    if (!aShadowRoot) return;
    for (auto& t : mTrees) {
      if (t.first == aShadowRoot) return;
    }
    mTrees.push_back({aShadowRoot, SnapshotSlots(aShadowRoot)});
  }
  // A change of `aParent`'s children that moves `aSubtree` (inserted or removed).
  void WatchChildren(uint32_t aParent, uint32_t aSubtree) {
    if (IsSlot(aParent) && ContainingShadow(aParent)) mParentSlots.push_back(aParent);
    Watch(mrt_dom_link(tJs->host, aParent, LINK_SHADOW_ROOT));
    if (uint32_t shadow = ContainingShadow(aParent); shadow && SubtreeHasSlot(aSubtree)) Watch(shadow);
  }
  void Finish(JSContext* cx) {
    for (auto& [root, before] : mTrees) {
      SlotAssignments after = SnapshotSlots(root);
      for (auto& [slot, nodes] : after) {
        auto it = std::find_if(before.begin(), before.end(), [&](auto& b) { return b.first == slot; });
        if (it == before.end() ? !nodes.empty() : it->second != nodes) SignalSlotChange(cx, slot);
      }
      for (auto& [slot, nodes] : before) {
        bool gone = std::none_of(after.begin(), after.end(), [&](auto& a) { return a.first == slot; });
        if (gone && !nodes.empty()) SignalSlotChange(cx, slot);
      }
    }
    for (uint32_t slot : mParentSlots) {
      if (ContainingShadow(slot) && mrt_dom_assigned_nodes(tJs->host, slot) == 0) SignalSlotChange(cx, slot);
    }
    for (auto& r : mRenamedSlots) {
      if (SlotName(r.mSlot) == r.mName) continue;
      if (r.mHadNodes || mrt_dom_assigned_nodes(tJs->host, r.mSlot) > 0) SignalSlotChange(cx, r.mSlot);
    }
  }
};

// An exception thrown by a callback the runtime calls (Gecko's CallbackObject reports it, at the
// window of the callback's realm: `aCallback`, or the current window)
static void ReportCallbackException(JSContext* cx, const char* aWhat, JS::HandleObject aCallback = nullptr) {
  ReportPendingException(cx, std::string("uncaught exception in a ") + aWhat + ":", aCallback);
}

// ---- mutation observers (dom/base/nsDOMMutationObserver.cpp, MutationObservers.cpp) ----
//
// Translated from Gecko with its names (DESIGN "MutationObserver, as built"). The notifications
// are made from the DOM funnels below (Insert, removeChild, SetAttr, removeAttribute, textContent,
// adoptNode and the batches bridge.js opens for innerHTML and replaceChildren), where Gecko's
// MutationObservers::Notify* calls are made from nsINode and Element.

static uint32_t ParentNode(uint32_t aNode) { return mrt_dom_link(tJs->host, aNode, LINK_PARENT); }
static uint32_t PreviousSibling(uint32_t aNode) { return mrt_dom_link(tJs->host, aNode, LINK_PREV); }
static uint32_t NextSibling(uint32_t aNode) { return mrt_dom_link(tJs->host, aNode, LINK_NEXT); }
static uint32_t FirstChild(uint32_t aNode) { return mrt_dom_link(tJs->host, aNode, LINK_FIRST); }
static uint32_t LastChild(uint32_t aNode) { return mrt_dom_link(tJs->host, aNode, LINK_LAST); }

// nsINode::SubtreeRoot: the document, the shadow root, or the root of a detached tree.
static uint32_t SubtreeRoot(uint32_t aNode) {
  while (uint32_t parent = ParentNode(aNode)) aNode = parent;
  return aNode;
}

// nsINode::AddMutationObserver, RemoveMutationObserver and SetMayHaveDOMMutationObserver
static void AddMutationObserver(nsMutationReceiver* r) {
  tJs->mo.mNodeObservers[r->mRegisterTarget].push_back(r);
  tJs->mo.mMayHaveDOMMutationObservers = true;
}
static void RemoveMutationObserver(nsMutationReceiver* r) {
  auto it = tJs->mo.mNodeObservers.find(r->mRegisterTarget);
  if (it == tJs->mo.mNodeObservers.end()) return;
  auto& list = it->second;
  list.erase(std::remove(list.begin(), list.end(), r), list.end());
  if (list.empty()) tJs->mo.mNodeObservers.erase(it);
}

// nsMutationReceiver::RemoveClones and DisconnectTransientReceiver
static void RemoveClones(nsMutationReceiver* r) {
  for (nsMutationReceiver* clone : r->mTransientReceivers) {
    if (clone->mRegisterTarget) {
      RemoveMutationObserver(clone);
      clone->mRegisterTarget = 0;
    }
    clone->mParent = nullptr;
  }
  r->mTransientReceivers.clear();
}

// nsMutationReceiver::Disconnect (the receiver is freed by its owner)
static void DisconnectReceiver(nsMutationReceiver* r) {
  if (r->mRegisterTarget) {
    RemoveMutationObserver(r);
    r->mRegisterTarget = 0;
  }
  r->mParent = nullptr;
  r->mTarget = 0;
  r->mObserver = nullptr;
  RemoveClones(r);
}

// nsDOMMutationObserver::GetReceiverFor (no animation receivers)
static nsMutationReceiver* GetReceiverFor(nsDOMMutationObserver* o, uint32_t aNode, bool aMayCreate) {
  for (auto& r : o->mReceivers) {
    if (r->Target() == aNode) return r.get();
  }
  if (!aMayCreate) return nullptr;
  auto r = std::make_unique<nsMutationReceiver>();
  r->mObserver = o;
  r->mTarget = aNode;
  r->mRegisterTarget = aNode;
  AddMutationObserver(r.get());
  o->mReceivers.push_back(std::move(r));
  return o->mReceivers.back().get();
}

// nsMutationReceiver::Create(aRegisterTarget, aParent): a transient receiver, kept by the
// observer's mTransientReceivers under its register target
static nsMutationReceiver* CreateTransientReceiver(nsDOMMutationObserver* o, uint32_t aRegisterTarget,
                                                   nsMutationReceiver* aParent) {
  auto r = std::make_unique<nsMutationReceiver>();
  r->mParent = aParent;
  r->mRegisterTarget = aRegisterTarget;
  aParent->mTransientReceivers.push_back(r.get());
  AddMutationObserver(r.get());
  for (auto& [node, list] : o->mTransientReceivers) {
    if (node == aRegisterTarget) {
      list.push_back(std::move(r));
      return list.back().get();
    }
  }
  o->mTransientReceivers.emplace_back(aRegisterTarget, std::vector<std::unique_ptr<nsMutationReceiver>>());
  o->mTransientReceivers.back().second.push_back(std::move(r));
  return o->mTransientReceivers.back().second.back().get();
}

static std::vector<std::unique_ptr<nsMutationReceiver>>* TransientReceiversOf(nsDOMMutationObserver* o, uint32_t aNode) {
  for (auto& [node, list] : o->mTransientReceivers) {
    if (node == aNode) return &list;
  }
  return nullptr;
}

// nsDOMMutationObserver::GetAllSubtreeObserversFor
static void GetAllSubtreeObserversFor(nsDOMMutationObserver* o, uint32_t aNode, std::vector<nsMutationReceiver*>& aReceivers) {
  auto contains = [&](nsMutationReceiver* r) { return std::find(aReceivers.begin(), aReceivers.end(), r) != aReceivers.end(); };
  for (uint32_t n = aNode; n; n = ParentNode(n)) {
    if (!tJs->mo.mNodeObservers.count(n)) continue;
    nsMutationReceiver* r = GetReceiverFor(o, n, false);
    if (r && r->Subtree() && !contains(r)) {
      aReceivers.push_back(r);
      if (o->mReceivers.size() == aReceivers.size()) return;
    }
    if (auto* transient = TransientReceiversOf(o, n)) {
      for (auto& t : *transient) {
        nsMutationReceiver* parent = t->GetParent();
        if (t->Subtree() && parent && !contains(parent)) aReceivers.push_back(parent);
      }
      if (o->mReceivers.size() == aReceivers.size()) return;
    }
  }
}

static bool MutationObserverMicroTask_Run(JSContext* cx, unsigned argc, JS::Value* vp);

// A microtask, queued as a promise reaction (the job queue runs it after the current script, in
// order with the page's own promise jobs). nsDOMMutationObserver::QueueMutationObserverMicroTask
static void QueueMutationObserverMicroTask(JSContext* cx) {
  JS::RootedObject promise(cx, JS::CallOriginalPromiseResolve(cx, JS::UndefinedHandleValue));
  JSFunction* fun = JS_NewFunction(cx, MutationObserverMicroTask_Run, 0, 0, "MutationObserverMicroTask");
  JS::RootedObject run(cx, fun ? JS_GetFunctionObject(fun) : nullptr);
  if (!promise || !run || !JS::AddPromiseReactions(cx, promise, run, run)) JS_ClearPendingException(cx);
}

// nsDOMMutationObserver::RescheduleForRun: the scheduled list is ordered by observer creation
static void RescheduleForRun(nsDOMMutationObserver* o) {
  auto& mo = tJs->mo;
  if (!mo.sScheduledMutationObservers) {
    QueueMutationObserverMicroTask(tJs->cx);
    mo.sScheduledMutationObservers.emplace();
  }
  auto& list = *mo.sScheduledMutationObservers;
  for (size_t i = 0; i < list.size(); i++) {
    if (list[i]->mId > o->mId) {
      list.insert(list.begin() + i, o);
      return;
    }
  }
  list.push_back(o);
}

// nsDOMMutationObserver::AddCurrentlyHandlingObserver
static void AddCurrentlyHandlingObserver(nsDOMMutationObserver* o, uint32_t aMutationLevel) {
  if (aMutationLevel > 1) AddCurrentlyHandlingObserver(o, aMutationLevel - 1);
  auto& handling = tJs->mo.sCurrentlyHandlingObservers;
  while (handling.size() < aMutationLevel) handling.emplace_back();
  auto& level = handling[aMutationLevel - 1];
  if (std::find(level.begin(), level.end(), o) == level.end()) level.push_back(o);
}

// nsDOMMutationObserver::ScheduleForRun
static void ScheduleForRun(nsDOMMutationObserver* o) {
  AddCurrentlyHandlingObserver(o, tJs->mo.sMutationLevel);
  if (o->mWaitingForRun) return;
  o->mWaitingForRun = true;
  RescheduleForRun(o);
}

// nsDOMMutationObserver::CurrentRecord: the record of the current mutation for this observer, made
// (and appended to the pending ones) by the first receiver that wants it
static nsDOMMutationRecord* CurrentRecord(nsDOMMutationObserver* o, const char* aType) {
  uint32_t level = tJs->mo.sMutationLevel;
  while (o->mCurrentMutations.size() < level) o->mCurrentMutations.push_back(nullptr);
  uint32_t last = level - 1;
  if (!o->mCurrentMutations[last]) {
    auto r = std::make_shared<nsDOMMutationRecord>();
    r->mType = aType;
    o->mCurrentMutations[last] = r;
    o->mPendingMutations.push_back(r);
    ScheduleForRun(o);
  }
  return o->mCurrentMutations[last].get();
}

// nsDOMMutationObserver::EnterMutationHandling and LeaveMutationHandling
static void EnterMutationHandling() { ++tJs->mo.sMutationLevel; }
static void LeaveMutationHandling() {
  auto& mo = tJs->mo;
  if (mo.sCurrentlyHandlingObservers.size() == mo.sMutationLevel && mo.sMutationLevel > 0) {
    std::vector<nsDOMMutationObserver*> obs = std::move(mo.sCurrentlyHandlingObservers.back());
    mo.sCurrentlyHandlingObservers.pop_back();
    for (nsDOMMutationObserver* o : obs) {
      if (o->mCurrentMutations.size() == mo.sMutationLevel) o->mCurrentMutations.pop_back();
    }
  }
  --mo.sMutationLevel;
}

// nsAutoMutationBatch: the changes made while it is open become one childList record per observer
// (removed nodes, then the nodes found between the previous and next siblings at the end).
class nsAutoMutationBatch {
 public:
  nsAutoMutationBatch() = default;
  nsAutoMutationBatch(uint32_t aTarget, bool aFromFirstToLast, bool aAllowNestedBatches) {
    Init(aTarget, aFromFirstToLast, aAllowNestedBatches);
  }
  ~nsAutoMutationBatch() { NodesAdded(); }

  void Init(uint32_t aTarget, bool aFromFirstToLast, bool aAllowNestedBatches) {
    auto& mo = tJs->mo;
    if (aTarget && mo.mMayHaveDOMMutationObservers) {
      if (mo.sCurrentBatch && !mo.sCurrentBatch->mAllowNestedBatches) return;
      mBatchTarget = aTarget;
      mFromFirstToLast = aFromFirstToLast;
      mAllowNestedBatches = aAllowNestedBatches;
      mPreviousBatch = mo.sCurrentBatch;
      mo.sCurrentBatch = this;
      EnterMutationHandling();
    }
  }
  void RemovalDone() { mRemovalDone = true; }
  static bool IsRemovalDone() { return tJs->mo.sCurrentBatch->mRemovalDone; }
  void SetPrevSibling(uint32_t aNode) { mPrevSibling = aNode; }
  void SetNextSibling(uint32_t aNode) { mNextSibling = aNode; }
  static bool IsBatching() { return tJs->mo.sCurrentBatch != nullptr; }
  static nsAutoMutationBatch* GetCurrentBatch() { return tJs->mo.sCurrentBatch; }
  static uint32_t GetBatchTarget() { return tJs->mo.sCurrentBatch->mBatchTarget; }

  static void UpdateObserver(nsDOMMutationObserver* aObserver, bool aWantsChildList) {
    auto& observers = tJs->mo.sCurrentBatch->mObservers;
    for (auto& bo : observers) {
      if (bo.first == aObserver) {
        if (aWantsChildList) bo.second = aWantsChildList;
        return;
      }
    }
    observers.push_back({aObserver, aWantsChildList});
  }

  static void NodeRemoved(uint32_t aChild) {
    nsAutoMutationBatch* b = tJs->mo.sCurrentBatch;
    if (b && !b->mRemovalDone) {
      if (b->mRemovedNodes.empty() || b->mRemovedNodes.back() != aChild) b->mRemovedNodes.push_back(aChild);
    }
  }

  void NodesAdded() {
    if (tJs->mo.sCurrentBatch != this) return;
    for (uint32_t c = mPrevSibling ? NextSibling(mPrevSibling) : FirstChild(mBatchTarget); c && c != mNextSibling;
         c = NextSibling(c)) {
      mAddedNodes.push_back(c);
    }
    Done();
  }

  void Done();

 private:
  nsAutoMutationBatch* mPreviousBatch = nullptr;
  std::vector<std::pair<nsDOMMutationObserver*, bool>> mObservers;  // BatchObserver
  std::vector<uint32_t> mRemovedNodes, mAddedNodes;
  uint32_t mBatchTarget = 0;
  bool mRemovalDone = false, mFromFirstToLast = false, mAllowNestedBatches = false;
  uint32_t mPrevSibling = 0, mNextSibling = 0;
};

void nsAutoMutationBatch::Done() {
  auto& mo = tJs->mo;
  if (mo.sCurrentBatch != this) return;
  mo.sCurrentBatch = mPreviousBatch;
  if (mObservers.empty()) {
    LeaveMutationHandling();
    return;
  }
  for (auto& [ob, wantsChildList] : mObservers) {
    std::vector<uint32_t> removedList;
    std::vector<nsMutationReceiver*> allObservers;
    GetAllSubtreeObserversFor(ob, mBatchTarget, allObservers);
    int32_t n = int32_t(mRemovedNodes.size());
    for (int32_t j = mFromFirstToLast ? 0 : n - 1; mFromFirstToLast ? j < n : j >= 0; mFromFirstToLast ? ++j : --j) {
      uint32_t removed = mRemovedNodes[j];
      if (wantsChildList) removedList.push_back(removed);
      for (nsMutationReceiver* r : allObservers) {
        nsMutationReceiver* orig = r->GetParent() ? r->GetParent() : r;
        if (GetReceiverFor(ob, removed, false) != orig) CreateTransientReceiver(ob, removed, orig);
      }
    }
    if (wantsChildList && (!mRemovedNodes.empty() || !mAddedNodes.empty())) {
      auto m = std::make_shared<nsDOMMutationRecord>();
      m->mType = "childList";
      m->mTarget = mBatchTarget;
      m->mRemovedNodes = std::move(removedList);
      m->mAddedNodes = mAddedNodes;
      m->mPreviousSibling = mPrevSibling;
      m->mNextSibling = mNextSibling;
      ob->mPendingMutations.push_back(std::move(m));
    }
    // always scheduled, so that the transient receivers are removed after the microtask
    ScheduleForRun(ob);
  }
  LeaveMutationHandling();
}

// nsMutationReceiverBase::ObservesAttr (nothing here is chrome-only): a filter names attributes in
// no namespace only
static bool ObservesAttr(nsMutationReceiver* r, uint32_t aRegisterTarget, uint32_t aElement, const std::string& aNamespace,
                         const std::string& aAttr) {
  if (r->GetParent()) return ObservesAttr(r->GetParent(), aRegisterTarget, aElement, aNamespace, aAttr);
  if (!r->Attributes() || (!r->Subtree() && aElement != r->Target()) ||
      (r->Subtree() && SubtreeRoot(aRegisterTarget) != SubtreeRoot(aElement))) {
    return false;
  }
  if (r->AllAttributes()) return true;
  if (!aNamespace.empty()) return false;
  auto& filters = r->AttributeFilter();
  return std::find(filters.begin(), filters.end(), aAttr) != filters.end();
}

// nsMutationReceiver::AttributeWillChange
static void Receiver_AttributeWillChange(nsMutationReceiver* r, uint32_t aElement, const std::string& aNamespace,
                                         const std::string& aAttribute) {
  if (nsAutoMutationBatch::IsBatching() || !ObservesAttr(r, r->RegisterTarget(), aElement, aNamespace, aAttribute)) return;
  nsDOMMutationRecord* m = CurrentRecord(r->Observer(), "attributes");
  if (!m->mTarget) {
    m->mTarget = aElement;
    m->mAttrName = aAttribute;
    if (!aNamespace.empty()) m->mAttrNamespace = aNamespace;
  }
  if (r->AttributeOldValue() && !m->mPrevValue) {
    const char* s;
    size_t len;
    if (mrt_dom_get_attr_ns(tJs->host, aElement, aNamespace.data(), aNamespace.size(), aAttribute.data(), aAttribute.size(), &s, &len)) {
      m->mPrevValue = std::string(s, len);
    }
  }
}

// nsMutationReceiver::CharacterDataWillChange
static void Receiver_CharacterDataWillChange(nsMutationReceiver* r, uint32_t aContent) {
  if (nsAutoMutationBatch::IsBatching() || !r->CharacterData() || (!r->Subtree() && aContent != r->Target()) ||
      (r->Subtree() && SubtreeRoot(r->RegisterTarget()) != SubtreeRoot(aContent))) {
    return;
  }
  nsDOMMutationRecord* m = CurrentRecord(r->Observer(), "characterData");
  if (!m->mTarget) m->mTarget = aContent;
  if (r->CharacterDataOldValue() && !m->mPrevValue) {
    const char* s;
    size_t len;
    mrt_dom_text_content(tJs->host, aContent, &s, &len);
    m->mPrevValue = std::string(s, len);
  }
}

// nsMutationReceiver::ContentAppended
static void Receiver_ContentAppended(nsMutationReceiver* r, uint32_t aFirstNewContent) {
  uint32_t parent = ParentNode(aFirstNewContent);
  bool wantsChildList = r->ChildList() && ((r->Subtree() && SubtreeRoot(r->RegisterTarget()) == SubtreeRoot(parent)) ||
                                           parent == r->Target());
  if (!wantsChildList) return;
  if (nsAutoMutationBatch::IsBatching()) {
    if (parent == nsAutoMutationBatch::GetBatchTarget()) nsAutoMutationBatch::UpdateObserver(r->Observer(), wantsChildList);
    return;
  }
  nsDOMMutationRecord* m = CurrentRecord(r->Observer(), "childList");
  if (m->mTarget) return;  // already handled
  m->mTarget = parent;
  for (uint32_t n = aFirstNewContent; n; n = NextSibling(n)) m->mAddedNodes.push_back(n);
  m->mPreviousSibling = PreviousSibling(aFirstNewContent);
}

// nsMutationReceiver::ContentInserted
static void Receiver_ContentInserted(nsMutationReceiver* r, uint32_t aChild) {
  uint32_t parent = ParentNode(aChild);
  bool wantsChildList = r->ChildList() && ((r->Subtree() && SubtreeRoot(r->RegisterTarget()) == SubtreeRoot(parent)) ||
                                           parent == r->Target());
  if (!wantsChildList) return;
  if (nsAutoMutationBatch::IsBatching()) {
    if (parent == nsAutoMutationBatch::GetBatchTarget()) nsAutoMutationBatch::UpdateObserver(r->Observer(), wantsChildList);
    return;
  }
  nsDOMMutationRecord* m = CurrentRecord(r->Observer(), "childList");
  if (m->mTarget) return;  // already handled
  m->mTarget = parent;
  m->mAddedNodes.push_back(aChild);
  m->mPreviousSibling = PreviousSibling(aChild);
  m->mNextSibling = NextSibling(aChild);
}

// nsMutationReceiver::ContentWillBeRemoved
static void Receiver_ContentWillBeRemoved(nsMutationReceiver* r, uint32_t aChild) {
  uint32_t parent = ParentNode(aChild);
  if (r->Subtree() && SubtreeRoot(parent) != SubtreeRoot(r->RegisterTarget())) return;
  if (nsAutoMutationBatch::IsBatching()) {
    // for example the HTML parser moving nodes in its context node
    if (nsAutoMutationBatch::IsRemovalDone()) return;
    if (nsAutoMutationBatch::GetBatchTarget() != parent) return;
    bool wantsChildList = r->ChildList() && (r->Subtree() || parent == r->Target());
    if (wantsChildList || r->Subtree()) {
      nsAutoMutationBatch::NodeRemoved(aChild);
      nsAutoMutationBatch::UpdateObserver(r->Observer(), wantsChildList);
    }
    return;
  }
  nsDOMMutationObserver* o = r->Observer();
  if (r->Subtree()) {
    // no transient receiver when the node already has one observing the same set of nodes
    nsMutationReceiver* orig = r->GetParent() ? r->GetParent() : r;
    if (GetReceiverFor(o, aChild, false) != orig) {
      bool transientExists = false;
      if (auto* transient = TransientReceiversOf(o, aChild)) {
        for (auto& t : *transient) {
          if (t->GetParent() == orig) transientExists = true;
        }
      }
      if (!transientExists) CreateTransientReceiver(o, aChild, orig);
    }
  }
  if (r->ChildList() && (r->Subtree() || parent == r->Target())) {
    nsDOMMutationRecord* m = CurrentRecord(o, "childList");
    if (m->mTarget) return;  // already handled
    m->mTarget = parent;
    m->mRemovedNodes.push_back(aChild);
    m->mPreviousSibling = PreviousSibling(aChild);
    m->mNextSibling = NextSibling(aChild);
  }
  // always scheduled, so that mTransientReceivers is cleared after the microtask
  ScheduleForRun(o);
}

// MutationObservers::Notify and ForEachAncestorObserver: the receivers on the node and on each of
// its ancestors, crossing from a shadow root to its host, inside one mutation level
// (nsDOMMutationEnterLeave). Nothing to do until a page has observed a node.
template <typename F>
static void NotifyMutationObservers(uint32_t aNode, F&& aNotify) {
  if (!tJs->mo.mMayHaveDOMMutationObservers) return;
  EnterMutationHandling();
  uint32_t node = aNode;
  while (node) {
    auto it = tJs->mo.mNodeObservers.find(node);
    if (it != tJs->mo.mNodeObservers.end()) {
      // a copy: a notification can add a transient receiver to a list
      std::vector<nsMutationReceiver*> observers = it->second;
      for (nsMutationReceiver* r : observers) aNotify(r);
    }
    uint32_t last = node;
    node = ParentNode(node);
    if (!node && mrt_dom_kind(tJs->host, last) == KIND_SHADOW_ROOT) node = mrt_dom_link(tJs->host, last, LINK_HOST);
  }
  LeaveMutationHandling();
}

// (the iterator XPathResults, the other observers of these notifications: below)
static void InvalidateXPathResults(uint32_t aNode);

static void FrameSrcdocWillChange(uint32_t aElement);
static void NotifyAttributeWillChange(uint32_t aElement, const std::string& aNamespace, const std::string& aAttribute) {
  if (aAttribute == "srcdoc" && aNamespace.empty() && !tJs->windows.empty()) FrameSrcdocWillChange(aElement);
  NotifyMutationObservers(aElement, [&](nsMutationReceiver* r) { Receiver_AttributeWillChange(r, aElement, aNamespace, aAttribute); });
  InvalidateXPathResults(aElement);
}
static void NotifyCharacterDataWillChange(uint32_t aContent) {
  NotifyMutationObservers(aContent, [&](nsMutationReceiver* r) { Receiver_CharacterDataWillChange(r, aContent); });
  InvalidateXPathResults(aContent);
}
static void NotifyContentAppended(uint32_t aContainer, uint32_t aFirstNewContent) {
  NotifyMutationObservers(aContainer, [&](nsMutationReceiver* r) { Receiver_ContentAppended(r, aFirstNewContent); });
  InvalidateXPathResults(aContainer);
}
static void NotifyContentInserted(uint32_t aContainer, uint32_t aChild) {
  NotifyMutationObservers(aContainer, [&](nsMutationReceiver* r) { Receiver_ContentInserted(r, aChild); });
  InvalidateXPathResults(aContainer);
}
static void NotifyContentWillBeRemoved(uint32_t aContainer, uint32_t aChild) {
  NotifyMutationObservers(aContainer, [&](nsMutationReceiver* r) { Receiver_ContentWillBeRemoved(r, aChild); });
  InvalidateXPathResults(aContainer);
}

// nsINode::InsertChildBefore's notification: children of a document and insertions before a node
// are ContentInserted, appends ContentAppended
static void NotifyChildAdded(uint32_t aParent, uint32_t aChild, bool aAppending) {
  if (aAppending && mrt_dom_kind(tJs->host, aParent) != KIND_DOCUMENT) NotifyContentAppended(aParent, aChild);
  else NotifyContentInserted(aParent, aChild);
}

// ---- live ranges and node iterators (DOM #ranges, #traversal) ----
//
// A live Range's boundary points, or a NodeIterator's root, reference and pointerBeforeReference,
// kept here so that the native mutations below can move them as the DOM's steps say (Gecko keeps
// them in nsRange and NodeIterator, mutation observers of their root). Offsets are UTF-16 units for
// character data and child indexes otherwise; JS passes them in. Nothing is walked while the table
// is empty.
enum LiveBoundaryKind : uint32_t { LIVE_RANGE = 0, LIVE_NODE_ITERATOR = 1 };
struct LiveBoundary {
  uint32_t kind;
  // a range: start node and offset, end node and offset; a node iterator: reference node,
  // pointerBeforeReference (0 or 1), root, unused
  uint32_t node1, offset1, node2, offset2;
  size_t index;
};

// The node's index among its parent's children (0 without a parent).
static uint32_t NodeIndex(uint32_t aNode) {
  uint32_t i = 0;
  for (uint32_t n = PreviousSibling(aNode); n; n = PreviousSibling(n)) ++i;
  return i;
}

// Whether aAncestor is aNode or one of its ancestors (in one tree: not across a shadow root).
static bool IsInclusiveAncestor(uint32_t aAncestor, uint32_t aNode) {
  for (uint32_t n = aNode; n; n = ParentNode(n)) {
    if (n == aAncestor) return true;
  }
  return false;
}

// The node that follows aNode's subtree in tree order, or 0.
static uint32_t FollowingSubtree(uint32_t aNode) {
  for (uint32_t n = aNode; n; n = ParentNode(n)) {
    if (uint32_t next = NextSibling(n)) return next;
  }
  return 0;
}

// The last inclusive descendant of aNode in tree order.
static uint32_t LastInclusiveDescendant(uint32_t aNode) {
  uint32_t n = aNode;
  while (uint32_t last = LastChild(n)) n = last;
  return n;
}

// NodeIterator's pre-removing steps for one iterator (DOM #nodeiterator-pre-removing-steps).
static void NodeIteratorPreRemoving(LiveBoundary* it, uint32_t aToBeRemoved) {
  uint32_t root = it->node2;
  if (mrt_dom_node_document(tJs->host, root) != mrt_dom_node_document(tJs->host, aToBeRemoved)) return;
  // (a node that holds the root is not one of the iterator's: DOM's node iterator collection)
  if (!IsInclusiveAncestor(aToBeRemoved, it->node1) || IsInclusiveAncestor(aToBeRemoved, root)) return;
  if (it->offset1) {
    uint32_t next = FollowingSubtree(aToBeRemoved);
    if (next && IsInclusiveAncestor(root, next)) {
      it->node1 = next;
      return;
    }
    it->offset1 = 0;
  }
  uint32_t previous = PreviousSibling(aToBeRemoved);
  it->node1 = previous ? LastInclusiveDescendant(previous) : ParentNode(aToBeRemoved);
}

// The removing steps' live range updates (DOM #concept-node-remove, steps 4 to 8), before aChild
// leaves aParent: a boundary inside aChild moves to (aParent, index), one after it in aParent
// moves back by one; then the node iterators' pre-removing steps.
static void LiveRangesRemoving(uint32_t aParent, uint32_t aChild) {
  if (tJs->ranges.empty()) return;
  uint32_t index = NodeIndex(aChild);
  for (LiveBoundary* r : tJs->ranges) {
    if (r->kind == LIVE_NODE_ITERATOR) {
      NodeIteratorPreRemoving(r, aChild);
      continue;
    }
    if (IsInclusiveAncestor(aChild, r->node1)) {
      r->node1 = aParent;
      r->offset1 = index;
    } else if (r->node1 == aParent && r->offset1 > index) {
      --r->offset1;
    }
    if (IsInclusiveAncestor(aChild, r->node2)) {
      r->node2 = aParent;
      r->offset2 = index;
    } else if (r->node2 == aParent && r->offset2 > index) {
      --r->offset2;
    }
  }
}

// The insertion steps' live range updates (DOM #concept-node-insert, step 6), after aChild was
// inserted into aParent: a boundary in aParent after aChild's index moves forward by one. (The DOM
// does it once for all of a fragment's nodes; once per node gives the same offsets.)
static void LiveRangesInserted(uint32_t aParent, uint32_t aChild) {
  if (tJs->ranges.empty()) return;
  uint32_t index = NodeIndex(aChild);
  for (LiveBoundary* r : tJs->ranges) {
    if (r->kind != LIVE_RANGE) continue;
    if (r->node1 == aParent && r->offset1 > index) ++r->offset1;
    if (r->node2 == aParent && r->offset2 > index) ++r->offset2;
  }
}

// Replace data's live range updates (DOM #concept-cd-replace, steps 8 to 11): aCount UTF-16 units
// at aOffset replaced by aLength units. Setting the whole data is aOffset 0 and an unbounded count.
static void LiveRangesReplaceData(uint32_t aNode, uint32_t aOffset, uint64_t aCount, uint32_t aLength) {
  if (tJs->ranges.empty()) return;
  uint64_t end = uint64_t(aOffset) + aCount;
  auto update = [&](uint32_t node, uint32_t& offset) {
    if (node != aNode) return;
    if (offset > aOffset && offset <= end) offset = aOffset;
    else if (offset > end) offset = uint32_t(int64_t(offset) + int64_t(aLength) - int64_t(aCount));
  };
  for (LiveBoundary* r : tJs->ranges) {
    if (r->kind != LIVE_RANGE) continue;
    update(r->node1, r->offset1);
    update(r->node2, r->offset2);
  }
}

static void FramesInserted(JSContext* cx, uint32_t aRoot);
static std::vector<size_t> FramesIn(uint32_t aChild);
static void CloseWindow(size_t aIndex, bool aRemoved = false);
static void FrameRemoved(uint32_t aFrame);
static void CallNodeHook(const char* aName, uint32_t aNode);

// nsINode::RemoveChildNode with notification; the frames removed end (nsFrameLoader::Destroy from
// the frame element's UnbindFromTree): their embedding window's __mrt.frameRemoved ends a
// cross-origin frame's runtime (B249), then their windows here are closed
static bool RemoveChildNode(uint32_t aParent, uint32_t aChild) {
  // (an open popover or dialog closes first, without events: UnbindFromTree of nsGenericHTMLElement and
  // HTMLDialogElement)
  if (mrt_dom_shown_within(tJs->host, aChild)) CallNodeHook("shownElementsRemoved", aChild);
  LiveRangesRemoving(aParent, aChild);
  NotifyContentWillBeRemoved(aParent, aChild);
  std::vector<size_t> frames = tJs->windows.empty() ? std::vector<size_t>() : FramesIn(aChild);
  bool removed = mrt_dom_remove(tJs->host, aParent, aChild);
  std::vector<uint32_t> elements;
  for (size_t i : frames) elements.push_back(tJs->windows[i].frame);
  for (uint32_t el : elements) FrameRemoved(el);
  for (size_t i : frames) CloseWindow(i, true);
  if (!frames.empty()) tJs->framesRemoved = true;
  return removed;
}

static bool MakeMutationRecordObject(JSContext* cx, const nsDOMMutationRecord& aRecord, JS::MutableHandleValue aResult);

// nsDOMMutationObserver::HandleMutation: the callback with the observer's records
static void HandleMutation(JSContext* cx, nsDOMMutationObserver* o) {
  o->mWaitingForRun = false;
  for (auto& r : o->mReceivers) RemoveClones(r.get());
  for (auto& [node, list] : o->mTransientReceivers) {
    for (auto& t : list) {
      if (t->mRegisterTarget) RemoveMutationObserver(t.get());
    }
  }
  o->mTransientReceivers.clear();
  if (o->mPendingMutations.empty()) return;
  std::vector<std::shared_ptr<nsDOMMutationRecord>> pending = std::move(o->mPendingMutations);
  o->mPendingMutations.clear();
  if (IsBlockedCallback(cx, o->mCallback)) return;
  JS::RootedObject records(cx, JS::NewArrayObject(cx, 0));
  if (!records) {
    JS_ClearPendingException(cx);
    return;
  }
  JS::RootedValue rec(cx);
  for (size_t i = 0; i < pending.size(); i++) {
    if (!MakeMutationRecordObject(cx, *pending[i], &rec) || !JS_SetElement(cx, records, uint32_t(i), rec)) {
      ReportCallbackException(cx, "MutationObserver callback");
      return;
    }
  }
  JS::RootedObject observer(cx, o->mReflector);
  JS::RootedValue callback(cx, JS::ObjectValue(*o->mCallback));
  JS::RootedValueArray<2> argv(cx);
  argv[0].setObject(*records);
  argv[1].setObject(*observer);
  JS::RootedValue rval(cx), thisv(cx, JS::ObjectValue(*observer));
  if (!JS::Call(cx, thisv, callback, argv, &rval)) {
    JS::RootedObject callbackObj(cx, o->mCallback);
    ReportCallbackException(cx, "MutationObserver callback", callbackObj);
  }
}

// Fires `slotchange` (bubbles, not composed, trusted) at each slot of the signal slot list, in
// signal order, through the prelude's __mrt.slotChange(slot).
static void FireSlotChangeEvents(JSContext* cx, const std::vector<uint32_t>& aSlots) {
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  JS::RootedValue mrt(cx), fn(cx), target(cx), rval(cx);
  if (!JS_GetProperty(cx, global, "__mrt", &mrt) || !mrt.isObject()) return ReportCallbackException(cx, "slotchange event");
  JS::RootedObject mrtObj(cx, &mrt.toObject());
  if (!JS_GetProperty(cx, mrtObj, "slotChange", &fn) || !fn.isObject()) return ReportCallbackException(cx, "slotchange event");
  for (uint32_t slot : aSlots) {
    if (!Wrap(cx, slot, &target)) return ReportCallbackException(cx, "slotchange event");
    if (!JS_CallFunctionValue(cx, mrtObj, fn, JS::HandleValueArray(target), &rval)) {
      ReportCustomElementException(cx, "slotchange listener");
    }
  }
}

// nsDOMMutationObserver::HandleMutationsInternal: the signal slot list is taken first, the
// observers' callbacks run in creation order, then the slots get their slotchange events.
static bool MutationObserverMicroTask_Run(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  auto& mo = tJs->mo;
  std::vector<uint32_t> signalList;
  if (mo.sPendingSignalSlots) {
    signalList = std::move(tJs->signalSlots);
    tJs->signalSlots.clear();
    mo.sPendingSignalSlots = false;
  }
  if (mo.sScheduledMutationObservers) {
    std::vector<nsDOMMutationObserver*> observers = std::move(*mo.sScheduledMutationObservers);
    mo.sScheduledMutationObservers.reset();
    for (nsDOMMutationObserver* o : observers) HandleMutation(cx, o);
  }
  FireSlotChangeEvents(cx, signalList);
  return true;
}

// DocGroup::SignalSlotChange (HTMLSlotElement::EnqueueSlotChangeEvent: once per slot until fired)
static void SignalSlotChange(JSContext* cx, uint32_t aSlot) {
  std::vector<uint32_t>& list = tJs->signalSlots;
  if (std::find(list.begin(), list.end(), aSlot) != list.end()) return;
  list.push_back(aSlot);
  if (!tJs->mo.sPendingSignalSlots) {
    QueueMutationObserverMicroTask(cx);
    tJs->mo.sPendingSignalSlots = true;
  }
}

// nsINode::ReplaceOrInsertBefore (not replacing): 0, or the DOMException code. The pre-insertion
// checks come first; a node is taken out of its old parent in a batch of its own; a fragment's
// children are taken out of it (back to front) and inserted in one batch on the parent.
//
// The caller has the custom element reactions scope (AutoCEReaction). One here would run the inserted
// elements' callbacks before those the caller has queued, such as disconnectedCallback of the
// elements it removed first (B465).
static int32_t InsertInternal(JSContext* cx, uint32_t parent, uint32_t child, uint32_t before) {
  bool deferFrames = tJs->deferNextFrames;
  tJs->deferNextFrames = false;
  if (int32_t r = mrt_dom_check_insert(tJs->host, parent, child, before)) return r;
  SlotChangeWatch slotWatch;
  slotWatch.WatchChildren(parent, child);
  uint32_t oldParent = ParentNode(child);
  if (oldParent) slotWatch.WatchChildren(oldParent, child);
  // inserting a node before itself inserts it before its next sibling
  uint32_t nodeToInsertBefore = before == child ? NextSibling(child) : before;
  // (a shadow root is a DocumentFragment: its children are inserted)
  bool isFragment = mrt_dom_kind(tJs->host, child) == KIND_FRAGMENT || mrt_dom_kind(tJs->host, child) == KIND_SHADOW_ROOT;
  std::vector<uint32_t> fragChildren;
  if (isFragment) {
    for (uint32_t c = FirstChild(child); c; c = NextSibling(c)) fragChildren.push_back(c);
  }
  // custom element reactions: what gets inserted, and whether it is moved out of the document first
  bool track = tJs->ce.mDefinitionCount != 0;
  bool wasConnected = track && !isFragment && IsConnected(child);

  if (oldParent) {
    nsAutoMutationBatch mb(oldParent, true, true);
    uint32_t previous = PreviousSibling(child), next = NextSibling(child);
    RemoveChildNode(oldParent, child);
    UpdateCustomControlsMoved(child, oldParent);
    if (nsAutoMutationBatch::GetCurrentBatch() == &mb) {
      mb.RemovalDone();
      mb.SetPrevSibling(previous);
      mb.SetNextSibling(next);
    }
  }

  if (isFragment) {
    {
      nsAutoMutationBatch mb(child, false, true);
      for (auto it = fragChildren.rbegin(); it != fragChildren.rend(); ++it) RemoveChildNode(child, *it);
    }
    nsAutoMutationBatch mb;
    nsAutoMutationBatch* mutationBatch = nsAutoMutationBatch::GetCurrentBatch();
    if (mutationBatch && mutationBatch != &mb) {
      mutationBatch = nullptr;
    } else {
      mb.Init(parent, true, true);
      mutationBatch = nsAutoMutationBatch::GetCurrentBatch();
    }
    if (mutationBatch) {
      mutationBatch->RemovalDone();
      mutationBatch->SetPrevSibling(nodeToInsertBefore ? PreviousSibling(nodeToInsertBefore) : LastChild(parent));
      mutationBatch->SetNextSibling(nodeToInsertBefore);
    }
    if (!fragChildren.empty()) {
      bool appending = mrt_dom_kind(tJs->host, parent) != KIND_DOCUMENT && !nodeToInsertBefore;
      for (uint32_t c : fragChildren) {
        mrt_dom_insert(tJs->host, parent, c, nodeToInsertBefore);
        LiveRangesInserted(parent, c);
        if (!appending) NotifyContentInserted(parent, c);
      }
      if (mutationBatch && !appending) mutationBatch->NodesAdded();
      if (appending) {
        NotifyContentAppended(parent, fragChildren[0]);
        if (mutationBatch) mutationBatch->NodesAdded();
      }
    }
  } else {
    mrt_dom_insert(tJs->host, parent, child, nodeToInsertBefore);
    LiveRangesInserted(parent, child);
    NotifyChildAdded(parent, child, !nodeToInsertBefore);
  }
  slotWatch.Finish(cx);
  if (track) {
    if (wasConnected) EnqueueDisconnectedReactions(child);
    if (IsConnected(parent)) {
      if (isFragment) {
        for (uint32_t c : fragChildren) EnqueueConnectedReactions(c);
      } else {
        EnqueueConnectedReactions(child);
      }
    }
    if (isFragment) {
      for (uint32_t c : fragChildren) UpdateCustomControlsMoved(c, parent);
    } else {
      UpdateCustomControlsMoved(child, parent);
    }
  }
  // the frames inserted get their windows (nsGenericHTMLFrameElement::BindToTree), now or, for
  // prelude.js's insertions, in its post-connection steps
  tJs->deferringFrames = deferFrames;
  if (isFragment) {
    for (uint32_t c : fragChildren) FramesInserted(cx, c);
  } else {
    FramesInserted(cx, child);
  }
  tJs->deferringFrames = false;
  return 0;
}

// The DOM's "move" (#concept-node-move) for ParentNode.moveBefore after its reference child is
// chosen: 0, or the DOMException code. The node leaves its old parent and enters the new one with
// the live range and node iterator steps of a removal and an insertion and one childList record
// for each parent, but without the removing and insertion steps: its frames keep their windows,
// its scripts and links are not inserted again, and a custom element gets connectedMoveCallback
// (or, without one, disconnectedCallback then connectedCallback, HTML's fallback) instead of the
// two callbacks of a removal and an insertion. The arena keeps it in its node document (the
// checks require the same shadow-including root). The caller ran mrt_dom_check_move.
static void MoveInternal(JSContext* cx, uint32_t parent, uint32_t node, uint32_t before) {
  AutoCEReaction ceReaction(cx);
  SlotChangeWatch slotWatch;
  slotWatch.WatchChildren(parent, node);
  uint32_t oldParent = ParentNode(node);
  slotWatch.WatchChildren(oldParent, node);
  {
    nsAutoMutationBatch mb(oldParent, true, true);
    uint32_t previous = PreviousSibling(node), next = NextSibling(node);
    LiveRangesRemoving(oldParent, node);
    NotifyContentWillBeRemoved(oldParent, node);
    mrt_dom_set_moving(tJs->host, true);
    mrt_dom_remove(tJs->host, oldParent, node);
    mrt_dom_set_moving(tJs->host, false);
    if (nsAutoMutationBatch::GetCurrentBatch() == &mb) {
      mb.RemovalDone();
      mb.SetPrevSibling(previous);
      mb.SetNextSibling(next);
    }
  }
  mrt_dom_insert(tJs->host, parent, node, before);
  LiveRangesInserted(parent, node);
  NotifyChildAdded(parent, node, !before);
  slotWatch.Finish(cx);
  if (tJs->ce.mDefinitionCount != 0 && IsConnected(parent)) {
    for (uint32_t n = node; n; n = NextInSubtree(n, node)) {
      if (mrt_dom_ce_state(tJs->host, n) != CE_CUSTOM) continue;
      CustomElementDefinition* definition = GetCustomElementDefinition(n);
      if (!definition || definition->mLocalName != LocalName(n)) continue;
      if (definition->mConnectedMoveCallback) {
        EnqueueLifecycleCallback(ElementCallbackType::eConnectedMove, n, {}, definition);
      } else {
        EnqueueLifecycleCallback(ElementCallbackType::eDisconnected, n, {}, definition);
        EnqueueLifecycleCallback(ElementCallbackType::eConnected, n, {}, definition);
      }
    }
  }
  UpdateCustomControlsMoved(node, parent);
}

static uint32_t WindowDocumentOfTree(uint32_t aNode);
static bool IsFrameElement(uint32_t aNode);
static MrtJs::FrameWindow* OpenWindowOfFrame(uint32_t aFrame);
static bool CreateFrameWindow(JSContext* cx, uint32_t aFrame);
static void CallWindowHook(JSContext* cx, JS::HandleObject global, const char* name, const JS::HandleValueArray& args);

static void TellFrameInserted(JSContext* cx, uint32_t aFrame, JS::HandleObject aParent, JS::HandleValue aElement);

// The window of one frame element, made as FramesInserted makes it, unless it has one or is not
// in a window's document.
static void FrameInserted(JSContext* cx, uint32_t aFrame) {
  if (!WindowDocumentOfTree(aFrame) || !IsFrameElement(aFrame) || OpenWindowOfFrame(aFrame)) return;
  if (!CreateFrameWindow(cx, aFrame)) return;
  JS::RootedObject parent(cx, WindowGlobalForDoc(mrt_dom_node_document(tJs->host, aFrame)));
  JS::RootedValue el(cx);
  if (parent && Wrap(cx, aFrame, &el)) TellFrameInserted(cx, aFrame, parent, el);
}

// The deferred frames that the post-connection steps did not reach (in a
// shadow tree, or removed and inserted again by a script) get their windows if still connected.
static void FlushDeferredFrames(JSContext* cx) {
  std::vector<uint32_t> roots = std::move(tJs->deferredFrameRoots);
  tJs->deferredFrameRoots.clear();
  for (uint32_t root : roots) {
    for (uint32_t n = root; n; n = NextInSubtree(n, root)) FrameInserted(cx, n);
  }
}

static void RemoveChildInternal(JSContext* cx, uint32_t parent, uint32_t child);

// nsINode::ReplaceOrInsertBefore replacing `child` by `node`: 0, or the DOMException code. As in
// Gecko, `node` leaves its old parent first, in a batch of its own; then `child` is removed and
// `node` inserted where it was, in one batch (one childList record). The caller has the reactions
// scope, as for InsertInternal.
static int32_t ReplaceInternal(JSContext* cx, uint32_t parent, uint32_t node, uint32_t child) {
  if (int32_t r = mrt_dom_check_replace(tJs->host, parent, node, child)) return r;
  uint32_t before = NextSibling(child);
  if (before == node) before = NextSibling(node);
  if (uint32_t oldParent = ParentNode(node)) {
    nsAutoMutationBatch mb(oldParent, true, true);
    uint32_t previous = PreviousSibling(node), next = NextSibling(node);
    RemoveChildInternal(cx, oldParent, node);
    if (nsAutoMutationBatch::GetCurrentBatch() == &mb) {
      mb.RemovalDone();
      mb.SetPrevSibling(previous);
      mb.SetNextSibling(next);
    }
  }
  nsAutoMutationBatch mb;
  if (node != child) {
    mb.Init(parent, true, true);
    RemoveChildInternal(cx, parent, child);
  }
  if (nsAutoMutationBatch::GetCurrentBatch() == &mb) {
    mb.RemovalDone();
    mb.SetPrevSibling(before ? PreviousSibling(before) : LastChild(parent));
    mb.SetNextSibling(before);
  }
  int32_t r = InsertInternal(cx, parent, node, before);
  mb.NodesAdded();
  return r;
}

// nsINode::RemoveChild after its checks: the removal with its slot, custom element and mutation
// observer notifications.
static void RemoveChildInternal(JSContext* cx, uint32_t parent, uint32_t child) {
  bool wasConnected = tJs->ce.mDefinitionCount != 0 && IsConnected(child);
  SlotChangeWatch slotWatch;
  slotWatch.WatchChildren(parent, child);
  RemoveChildNode(parent, child);
  slotWatch.Finish(cx);
  UpdateCustomControlsMoved(child, parent);
  if (wasConnected) EnqueueDisconnectedReactions(child);
}

// Node.textContent's setter: a text or comment node's data (CharacterData::SetData), or an element's
// or fragment's children replaced by one text node in a batch (nsContentUtils::SetNodeTextContent,
// without the text node reuse it skips when the document has mutation observers).
static void SetTextContent(JSContext* cx, uint32_t aNode, const std::string& aValue) {
  int kind = mrt_dom_kind(tJs->host, aNode);
  if (kind == KIND_TEXT || kind == KIND_COMMENT) {
    NotifyCharacterDataWillChange(aNode);
    mrt_dom_set_text_content(tJs->host, aNode, aValue.data(), aValue.size());
    LiveRangesReplaceData(aNode, 0, UINT64_MAX / 2, 0);
    return;
  }
  if (kind != KIND_ELEMENT && kind != KIND_FRAGMENT && kind != KIND_SHADOW_ROOT) return;
  nsAutoMutationBatch mb(aNode, true, false);
  while (uint32_t first = FirstChild(aNode)) RemoveChildInternal(cx, aNode, first);
  mb.RemovalDone();
  if (aValue.empty()) return;
  uint32_t text = mrt_dom_create_text(tJs->host, aValue.data(), aValue.size());
  mrt_dom_insert(tJs->host, aNode, text, 0);
  LiveRangesInserted(aNode, text);
  NotifyChildAdded(aNode, text, true);
  mb.NodesAdded();
}

// An element's text set with its first text node kept (nsContentUtils::SetNodeTextContent with
// aTryReuse), for the setters Gecko passes that for; the others replace the node (SetTextContent).
//
// The page sees which one it is: the text node stays the same one, a characterData observer hears of
// it, and every other child goes with a record of its own, because Gecko opens no mutation batch here.
// Without a text node to keep, or for an empty value, the text is set as by SetTextContent.
static void SetTextContentReusingText(JSContext* cx, uint32_t aElement, const std::string& aValue) {
  auto isText = [](uint32_t n) { return mrt_dom_kind(tJs->host, n) == KIND_TEXT; };
  if (!aValue.empty()) {
    uint32_t first;
    while ((first = FirstChild(aElement)) && !isText(first)) RemoveChildInternal(cx, aElement, first);
    if (first) {
      SetTextContent(cx, first, aValue);
      for (uint32_t last; (last = LastChild(aElement)) != first;) RemoveChildInternal(cx, aElement, last);
      return;
    }
  }
  SetTextContent(cx, aElement, aValue);
}

// __mrtReplaceChildren(target, node): ParentNode.replaceChildren after the nodes and strings are
// made into one node (nsINode::ReplaceChildren): the children removed and `node` appended in a
// batch that allows nested ones. `node` may be null.
static bool Global_mrtReplaceChildren(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  AutoCEReaction ceReaction(cx);
  uint32_t target, node = 0;
  if (!ArgNode(cx, args, 0, &target) || !ArgNode(cx, args, 1, &node, true)) return false;
  if (node) {
    if (int32_t r = mrt_dom_check_insert(tJs->host, target, node, 0)) return ThrowDOMException(cx, r);
  }
  nsAutoMutationBatch mb(target, true, true);
  while (uint32_t first = FirstChild(target)) RemoveChildInternal(cx, target, first);
  mb.RemovalDone();
  if (node) {
    if (int32_t r = InsertInternal(cx, target, node, 0)) return ThrowDOMException(cx, r);
    mb.NodesAdded();
  }
  args.rval().setUndefined();
  return true;
}

// ---- the natives of Range and NodeIterator (prelude.js) ----

// A holder owns its record: it is in the table while the holder lives, and the finalizer takes it
// out (during the context's last GC too, while tJs still points at its MrtJs). A native Range
// (native_ranges.h) owns its record the same way, without a holder.
static void DeleteLiveBoundary(LiveBoundary* r) {
  if (!r) return;
  if (tJs) {
    std::vector<LiveBoundary*>& table = tJs->ranges;
    LiveBoundary* last = table.back();
    table[r->index] = last;
    last->index = r->index;
    table.pop_back();
  }
  delete r;
}
// A new record in the table (its owner deletes it with DeleteLiveBoundary).
static LiveBoundary* NewLiveBoundary(uint32_t kind, uint32_t node1, uint32_t offset1, uint32_t node2, uint32_t offset2) {
  auto* r = new LiveBoundary{kind, node1, offset1, node2, offset2, tJs->ranges.size()};
  tJs->ranges.push_back(r);
  return r;
}
// A NodeFilter's acceptNode as Web IDL calls a callback interface's operation
// (#call-a-user-objects-operation), for the native NodeIterator and TreeWalker (native_traversal.h),
// in the realm of the filter object, so that the TypeErrors of a missing or uncallable acceptNode,
// or of a revoked proxy, are that realm's. A filter of a closed frame window is not called (Gecko's
// CallSetup: NotSupportedError).
static bool CallNodeFilter(JSContext* cx, JS::HandleValue filterValue, JS::HandleValue nodeValue, JS::MutableHandleValue result) {
  if (!filterValue.isObject()) return ThrowTypeError(cx, "NodeFilter: not an object");
  JS::RootedObject filter(cx, &filterValue.toObject());
  JSObject* target = js::IsCrossCompartmentWrapper(filter) ? js::UncheckedUnwrap(filter) : filter.get();
  JS::RootedObject global(cx, JS::GetNonCCWObjectGlobal(target));
  if (MrtJs::FrameWindow* w = FrameWindowOf(global); w && w->closed) {
    return ThrowNamedDOMException(cx, "NotSupportedError", "Refusing to execute function from window whose document is no longer active.");
  }
  JS::RootedValue rval(cx);
  {
    JSAutoRealm ar(cx, global);
    JS::RootedValue f(cx, JS::ObjectValue(*filter)), node(cx, nodeValue);
    if (!JS_WrapValue(cx, &f) || !JS_WrapValue(cx, &node)) return false;
    if (JS::IsCallable(&f.toObject())) {
      if (!JS::Call(cx, JS::UndefinedHandleValue, f, JS::HandleValueArray(node), &rval)) return false;
    } else {
      JS::RootedObject object(cx, &f.toObject());
      JS::RootedValue accept(cx);
      if (!JS_GetProperty(cx, object, "acceptNode", &accept)) return false;
      if (!accept.isObject() || !JS::IsCallable(&accept.toObject())) {
        return ThrowTypeError(cx, "NodeFilter: 'acceptNode' property is not callable.");
      }
      if (!JS::Call(cx, f, accept, JS::HandleValueArray(node), &rval)) return false;
    }
  }
  if (!JS_WrapValue(cx, &rval)) return false;
  result.set(rval);
  return true;
}

// __mrtCallListener(listener, target, event, what, reported): an event listener's callback called as
// Web IDL calls a callback interface's operation (#call-a-user-objects-operation), in the realm of the
// listener object: a callable one with `target` as this, otherwise its handleEvent with the listener
// as this. So the TypeError of an uncallable handleEvent, or of a revoked proxy, is that realm's
// (Gecko's CallSetup enters the callback's realm first), and the page's Function.prototype.call is
// not used. What it throws is reported at the listener's realm's window, led by `what` on the console
// (ReportPendingException, with the place of a thrown value that is not an Error), and `reported` is
// returned; otherwise undefined.
// The call itself, for __mrtCallListener and native dispatch (native_dispatch.h): *reported when the
// listener threw and it was reported.
static bool CallListenerReporting(JSContext* cx, JS::HandleValue listenerValue, JS::HandleValue thisArg, JS::HandleValue eventArg,
                                  const std::string& what, bool* reported) {
  *reported = false;
  if (!listenerValue.isObject()) return ThrowTypeError(cx, "EventListener: not an object");
  JS::RootedObject listener(cx, &listenerValue.toObject());
  if (IsBlockedCallback(cx, listener)) return true;
  JSObject* target = js::IsCrossCompartmentWrapper(listener) ? js::UncheckedUnwrap(listener) : listener.get();
  JS::RootedObject global(cx, JS::GetNonCCWObjectGlobal(target));
  JS::RootedValue rval(cx);
  bool ok;
  {
    JSAutoRealm ar(cx, global);
    JS::RootedValue f(cx, JS::ObjectValue(*listener)), thisv(cx, thisArg), event(cx, eventArg);
    if (!JS_WrapValue(cx, &f) || !JS_WrapValue(cx, &thisv) || !JS_WrapValue(cx, &event)) return false;
    if (JS::IsCallable(&f.toObject())) {
      ok = JS::Call(cx, thisv, f, JS::HandleValueArray(event), &rval);
    } else {
      JS::RootedObject object(cx, &f.toObject());
      JS::RootedValue handleEvent(cx);
      ok = JS_GetProperty(cx, object, "handleEvent", &handleEvent);
      if (ok && (!handleEvent.isObject() || !JS::IsCallable(&handleEvent.toObject()))) {
        ok = ThrowTypeError(cx, "Property 'handleEvent' is not callable.");
      }
      if (ok) ok = JS::Call(cx, f, handleEvent, JS::HandleValueArray(event), &rval);
    }
  }
  if (ok) return true;
  if (!JS_IsExceptionPending(cx)) return StoppedScriptEndsHere(cx);  // (uncatchable)
  ReportPendingException(cx, what, listener);
  *reported = true;
  return true;
}
static bool Global_mrtCallListener(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  std::string what;
  if (!ArgUTF8(cx, args.get(3), what)) return false;
  bool reported;
  if (!CallListenerReporting(cx, args.get(0), args.get(1), args.get(2), what, &reported)) return false;
  if (reported) args.rval().set(args.get(4));
  else args.rval().setUndefined();
  return true;
}

// __mrtInvoke(where, f, thisArg, args, what, reported): f called with thisArg and the array args, as
// Web IDL invokes a callback function with "report": its result, or, when it throws, `reported`,
// the exception reported at the window of `where`'s realm (the callback; the window of a string
// timer) led by `what` on the console, with the place of a thrown value that is not an Error
// (ReportPendingException). A true seventh argument is Web IDL's "rethrow" instead: the exception
// goes to the caller (callPage). In a blocked window (BlockScripts) `f` is not called, and the
// result is undefined; so it is when `where` is a blocked callback that `f`, the runtime's, calls.
static bool Global_mrtInvoke(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!args.get(1).isObject() || !args.get(3).isObject()) return ThrowTypeError(cx, "__mrtInvoke: (where, f, this, args)");
  JS::RootedObject where(cx, args.get(0).isObject() ? &args[0].toObject() : nullptr);
  if (IsBlockedCallback(cx, &args[1].toObject()) || (where && JS::IsCallable(where) && IsBlockedCallback(cx, where))) {
    args.rval().setUndefined();
    return true;
  }
  std::string what;
  if (!ArgUTF8(cx, args.get(4), what)) return false;
  JS::RootedObject array(cx, &args[3].toObject());
  uint32_t length = 0;
  if (!JS::GetArrayLength(cx, array, &length)) return false;
  JS::RootedValueVector callArgs(cx);
  if (!callArgs.resize(length)) return false;
  for (uint32_t i = 0; i < length; i++) {
    if (!JS_GetElement(cx, array, i, callArgs[i])) return false;
  }
  JS::RootedValue f(cx, args[1]), rval(cx);
  if (JS::Call(cx, args.get(2), f, JS::HandleValueArray(callArgs), &rval)) {
    args.rval().set(rval);
    return true;
  }
  if (!JS_IsExceptionPending(cx)) {  // (uncatchable)
    args.rval().setUndefined();
    return StoppedScriptEndsHere(cx);
  }
  if (JS::ToBoolean(args.get(6))) return false;
  ReportPendingException(cx, what, where);
  args.rval().set(args.get(5));
  return true;
}

// DOM #concept-text-split steps 7.2 to 7.5, the live ranges' part of splitting a Text node
// (Text.splitText, native_nodes.h), after newNode was inserted after node and before node's data is
// cut: a boundary in node past offset moves into newNode, and one in the parent right after node
// moves past newNode.
static void LiveRangesSplitText(uint32_t node, uint32_t newNode, uint32_t offset) {
  uint32_t parent = ParentNode(node);
  uint32_t after = parent ? NodeIndex(node) + 1 : 0;
  for (LiveBoundary* r : tJs->ranges) {
    if (r->kind != LIVE_RANGE) continue;
    auto move = [&](uint32_t& n, uint32_t& o) {
      if (n == node && o > offset) {
        n = newNode;
        o -= offset;
      } else if (parent && n == parent && o == after) {
        ++o;
      }
    };
    move(r->node1, r->offset1);
    move(r->node2, r->offset2);
  }
}

// DOM #dom-node-normalize steps 6.1 and 6.2, normalize's live range steps for one Text node
// (`current`) merged into node (native_nodes.h), before it is removed: a boundary in current moves
// into node past `length`, one in the parent at current's index to (node, length).
static void LiveRangesMergeText(uint32_t node, uint32_t current, uint32_t length) {
  uint32_t parent = ParentNode(current);
  uint32_t index = parent ? NodeIndex(current) : 0;
  for (LiveBoundary* r : tJs->ranges) {
    if (r->kind != LIVE_RANGE) continue;
    auto move = [&](uint32_t& n, uint32_t& o) {
      if (n == current) {
        n = node;
        o += length;
      } else if (parent && n == parent && o == index) {
        n = node;
        o = length;
      }
    };
    move(r->node1, r->offset1);
    move(r->node2, r->offset2);
  }
}

// ---- MutationObserver and MutationRecord (dom/webidl/MutationObserver.webidl) ----

// The observer's reflector holds it in slot 0 and traces its callback. The reflector is traced from
// TracePreserved while the observer observes or has records to deliver, and is a weak pointer
// otherwise: SweepCache frees the observer when it dies (Gecko frees it with its last reference).
static void MutationObserver_trace(JSTracer* trc, JSObject* obj) {
  auto* o = JS::GetMaybePtrFromReservedSlot<nsDOMMutationObserver>(obj, 0);
  if (o && o->mCallback.unbarrieredGet()) JS::TraceEdge(trc, &o->mCallback, "MutationObserver callback");
}
static const JSClassOps kMutationObserverOps = {nullptr, nullptr, nullptr, nullptr, nullptr,
                                                nullptr, nullptr, nullptr, nullptr, MutationObserver_trace};
static const JSClass kMutationObserverClass = {"MutationObserver", JSCLASS_HAS_RESERVED_SLOTS(1), &kMutationObserverOps};

// nsDOMMutationObserver::Constructor
static bool MutationObserver_constructor(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!args.isConstructing()) {
    return ThrowTypeError(cx, "MutationObserver constructor: 'new' is required");
  }
  if (!args.get(0).isObject()) {
    return ThrowTypeError(cx, "MutationObserver constructor: Argument 1 is not an object.");
  }
  if (!JS::IsCallable(&args[0].toObject())) {
    return ThrowTypeError(cx, "MutationObserver constructor: Argument 1 is not callable.");
  }
  JS::RootedObject obj(cx, JS_NewObjectForConstructor(cx, &kMutationObserverClass, args));
  if (!obj) return false;
  auto o = std::make_unique<nsDOMMutationObserver>();
  o->mReflector = obj;
  o->mCallback = &args[0].toObject();
  o->mId = ++tJs->mo.sCount;
  JS::SetReservedSlot(obj, 0, JS::PrivateValue(o.get()));
  tJs->mo.mObservers.push_back(std::move(o));
  args.rval().setObject(*obj);
  return true;
}

static bool ThisObserver(JSContext* cx, const JS::CallArgs& args, const char* aMethod, nsDOMMutationObserver** aOut) {
  JSObject* obj = args.thisv().isObject() ? &args.thisv().toObject() : nullptr;
  *aOut = obj && JS::GetClass(obj) == &kMutationObserverClass ? JS::GetMaybePtrFromReservedSlot<nsDOMMutationObserver>(obj, 0) : nullptr;
  if (!*aOut) {
    std::string m = std::string("'") + aMethod + "' called on an object that does not implement interface MutationObserver.";
    return ThrowTypeError(cx, "%s", m.c_str());
  }
  return true;
}

// A dictionary member: false when it is undefined (not passed), with its value in *aValue
static bool DictMember(JSContext* cx, JS::HandleObject aDict, const char* aName, JS::MutableHandleValue aValue) {
  if (!aDict) {
    aValue.setUndefined();
    return true;
  }
  return JS_GetProperty(cx, aDict, aName, aValue);
}

// nsDOMMutationObserver::Observe (MutationObserverInit's members read in WebIDL's order)
static bool MutationObserver_observe(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  nsDOMMutationObserver* o;
  if (!ThisObserver(cx, args, "observe", &o)) return false;
  uint32_t target = 0;
  if (!args.get(0).isObject()) {
    return ThrowTypeError(cx, "MutationObserver.observe: Argument 1 is not an object.");
  }
  bool targetIsAttr;
  if (!IsAttrValue(cx, args.get(0), &targetIsAttr)) return false;
  if (!targetIsAttr && !ArgNode(cx, args, 0, &target)) {
    JS_ClearPendingException(cx);
    return ThrowTypeError(cx, "MutationObserver.observe: Argument 1 does not implement interface Node.");
  }
  JS::RootedObject dict(cx);
  if (args.get(1).isObject()) {
    dict = &args[1].toObject();
  } else if (!args.get(1).isNullOrUndefined()) {
    return ThrowTypeError(cx, "MutationObserver.observe: Argument 2 can't be converted to a dictionary.");
  }
  JS::RootedValue v(cx);
  // attributeFilter, attributeOldValue, attributes, characterData, characterDataOldValue, childList, subtree
  std::optional<std::vector<std::string>> attributeFilter;
  if (!DictMember(cx, dict, "attributeFilter", &v)) return false;
  if (!v.isUndefined()) {
    bool isArray = false;
    if (!v.isObject() || !JS::IsArrayObject(cx, v, &isArray) || !isArray) {
      JS_ClearPendingException(cx);
      return ThrowTypeError(cx, "MutationObserver.observe: 'attributeFilter' member of MutationObserverInit can't be converted to a sequence.");
    }
    JS::RootedObject arr(cx, &v.toObject());
    uint32_t len;
    if (!JS::GetArrayLength(cx, arr, &len)) return false;
    attributeFilter.emplace();
    JS::RootedValue item(cx);
    for (uint32_t i = 0; i < len; i++) {
      std::string name;
      if (!JS_GetElement(cx, arr, i, &item) || !ArgUTF8(cx, item, name)) return false;
      attributeFilter->push_back(std::move(name));
    }
  }
  std::optional<bool> attributeOldValue, attributes, characterData, characterDataOldValue;
  bool childList = false, subtree = false;
  for (auto [name, member] : {std::pair{"attributeOldValue", &attributeOldValue}, std::pair{"attributes", &attributes},
                              std::pair{"characterData", &characterData}, std::pair{"characterDataOldValue", &characterDataOldValue}}) {
    if (!DictMember(cx, dict, name, &v)) return false;
    if (!v.isUndefined()) *member = JS::ToBoolean(v);
  }
  if (!DictMember(cx, dict, "childList", &v)) return false;
  childList = JS::ToBoolean(v);
  if (!DictMember(cx, dict, "subtree", &v)) return false;
  subtree = JS::ToBoolean(v);

  bool attrs = attributes.value_or(false);
  bool charData = characterData.value_or(false);
  bool attrOld = attributeOldValue.value_or(false);
  bool charDataOld = characterDataOldValue.value_or(false);
  if (!attributes && (attributeOldValue || attributeFilter)) attrs = true;
  if (!characterData && characterDataOldValue) charData = true;
  if (!(childList || attrs || charData)) {
    return ThrowTypeError(cx, "MutationObserver.observe: One of 'childList', 'attributes', 'characterData' must not be false.");
  }
  if (attributeOldValue && *attributeOldValue && !attrs) {
    return ThrowTypeError(cx, "MutationObserver.observe: If 'attributeOldValue' is true, 'attributes' must not be false.");
  }
  if (attributeFilter && !attrs) {
    return ThrowTypeError(cx, "MutationObserver.observe: If 'attributesFilter' is present, 'attributes' must not be false.");
  }
  if (characterDataOldValue && *characterDataOldValue && !charData) {
    return ThrowTypeError(cx, "MutationObserver.observe: If 'characterDataOldValue' is true, 'characterData' must not be false.");
  }
  // An Attr target is accepted but never gets a record, so it needs no receiver.
  //
  // Gecko puts the receiver on the Attr's slots, but it sends attribute, character data and child
  // list notifications only to the owner element and the element's ancestors. An Attr has no parent
  // and no children, so nothing ever reaches that receiver; an observer on only Attrs is the same
  // as one observing nothing (B378: ClarityAutomate observes XPath attribute results).
  if (targetIsAttr) {
    args.rval().setUndefined();
    return true;
  }
  nsMutationReceiver* r = GetReceiverFor(o, target, true);
  r->mChildList = childList;
  r->mAttributes = attrs;
  r->mCharacterData = charData;
  r->mSubtree = subtree;
  r->mAttributeOldValue = attrOld;
  r->mCharacterDataOldValue = charDataOld;
  r->mAttributeFilter = attributeFilter ? std::move(*attributeFilter) : std::vector<std::string>();
  r->mAllAttributes = !attributeFilter;
  RemoveClones(r);
  args.rval().setUndefined();
  return true;
}

// nsDOMMutationObserver::Disconnect
static bool MutationObserver_disconnect(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  nsDOMMutationObserver* o;
  if (!ThisObserver(cx, args, "disconnect", &o)) return false;
  for (auto& r : o->mReceivers) DisconnectReceiver(r.get());
  o->mReceivers.clear();
  o->mCurrentMutations.clear();
  o->mPendingMutations.clear();
  args.rval().setUndefined();
  return true;
}

// nsDOMMutationObserver::TakeRecords
static bool MutationObserver_takeRecords(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  nsDOMMutationObserver* o;
  if (!ThisObserver(cx, args, "takeRecords", &o)) return false;
  std::vector<std::shared_ptr<nsDOMMutationRecord>> pending = std::move(o->mPendingMutations);
  o->mPendingMutations.clear();
  JS::RootedObject records(cx, JS::NewArrayObject(cx, 0));
  if (!records) return false;
  JS::RootedValue rec(cx);
  for (size_t i = 0; i < pending.size(); i++) {
    if (!MakeMutationRecordObject(cx, *pending[i], &rec) || !JS_SetElement(cx, records, uint32_t(i), rec)) return false;
  }
  args.rval().setObject(*records);
  return true;
}

static const JSFunctionSpec kMutationObserverFns[] = {
    JS_FN("observe", MutationObserver_observe, 1, JSPROP_ENUMERATE),
    JS_FN("disconnect", MutationObserver_disconnect, 0, JSPROP_ENUMERATE),
    JS_FN("takeRecords", MutationObserver_takeRecords, 0, JSPROP_ENUMERATE), JS_FS_END};

// A MutationRecord: its values in reserved slots, read by the prototype's getters. addedNodes and
// removedNodes are one array each ([SameObject]), with NodeList's prototype when there is one.
enum MutationRecordSlot { MR_TYPE, MR_TARGET, MR_ADDED, MR_REMOVED, MR_PREVIOUS, MR_NEXT, MR_ATTR_NAME, MR_ATTR_NS, MR_OLD_VALUE, MR_SLOTS };
static const JSClass kMutationRecordClass = {"MutationRecord", JSCLASS_HAS_RESERVED_SLOTS(MR_SLOTS)};

static bool NodeOrNull(JSContext* cx, uint32_t aNode, JS::MutableHandleValue aOut) {
  if (!aNode) {
    aOut.setNull();
    return true;
  }
  return Wrap(cx, aNode, aOut);
}

// (an array of the nodes; the record's getter makes it a static NodeList on its first read)
static bool NodeListOf(JSContext* cx, const std::vector<uint32_t>& aNodes, JS::MutableHandleValue aOut) {
  JS::RootedObject arr(cx, JS::NewArrayObject(cx, aNodes.size()));
  if (!arr) return false;
  JS::RootedValue node(cx);
  for (size_t i = 0; i < aNodes.size(); i++) {
    if (!Wrap(cx, aNodes[i], &node) || !JS_SetElement(cx, arr, uint32_t(i), node)) return false;
  }
  aOut.setObject(*arr);
  return true;
}
static bool MutationRecordList(JSContext* cx, JS::HandleObject record, int slot, JS::MutableHandleValue rval);

static bool MakeMutationRecordObject(JSContext* cx, const nsDOMMutationRecord& r, JS::MutableHandleValue aResult) {
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  JS::RootedObject proto(cx, &JS::GetReservedSlot(global, SLOT_MUTATION_RECORD).toObject());
  JS::RootedObject obj(cx, JS_NewObjectWithGivenProto(cx, &kMutationRecordClass, proto));
  if (!obj) return false;
  JS::RootedValue v(cx);
  if (!NewString(cx, r.mType, strlen(r.mType), &v)) return false;
  JS::SetReservedSlot(obj, MR_TYPE, v);
  if (!NodeOrNull(cx, r.mTarget, &v)) return false;
  JS::SetReservedSlot(obj, MR_TARGET, v);
  if (!NodeListOf(cx, r.mAddedNodes, &v)) return false;
  JS::SetReservedSlot(obj, MR_ADDED, v);
  if (!NodeListOf(cx, r.mRemovedNodes, &v)) return false;
  JS::SetReservedSlot(obj, MR_REMOVED, v);
  if (!NodeOrNull(cx, r.mPreviousSibling, &v)) return false;
  JS::SetReservedSlot(obj, MR_PREVIOUS, v);
  if (!NodeOrNull(cx, r.mNextSibling, &v)) return false;
  JS::SetReservedSlot(obj, MR_NEXT, v);
  v.setNull();
  if (r.mAttrName && !NewString(cx, r.mAttrName->data(), r.mAttrName->size(), &v)) return false;
  JS::SetReservedSlot(obj, MR_ATTR_NAME, v);
  v.setNull();
  if (r.mAttrNamespace && !NewString(cx, r.mAttrNamespace->data(), r.mAttrNamespace->size(), &v)) return false;
  JS::SetReservedSlot(obj, MR_ATTR_NS, v);
  v.setNull();
  if (r.mPrevValue && !NewString(cx, r.mPrevValue->data(), r.mPrevValue->size(), &v)) return false;
  JS::SetReservedSlot(obj, MR_OLD_VALUE, v);
  aResult.setObject(*obj);
  return true;
}

template <int Slot>
static bool MutationRecord_get(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* obj = args.thisv().isObject() ? &args.thisv().toObject() : nullptr;
  if (!obj || JS::GetClass(obj) != &kMutationRecordClass) {
    return ThrowTypeError(cx, "'get' called on an object that does not implement interface MutationRecord.");
  }
  if (Slot == MR_ADDED || Slot == MR_REMOVED) {
    JS::RootedObject record(cx, obj);
    return MutationRecordList(cx, record, Slot, args.rval());
  }
  args.rval().set(JS::GetReservedSlot(obj, Slot));
  return true;
}

static const JSPropertySpec kMutationRecordProps[] = {
    JS_PSG("type", MutationRecord_get<MR_TYPE>, JSPROP_ENUMERATE),
    JS_PSG("target", MutationRecord_get<MR_TARGET>, JSPROP_ENUMERATE),
    JS_PSG("addedNodes", MutationRecord_get<MR_ADDED>, JSPROP_ENUMERATE),
    JS_PSG("removedNodes", MutationRecord_get<MR_REMOVED>, JSPROP_ENUMERATE),
    JS_PSG("previousSibling", MutationRecord_get<MR_PREVIOUS>, JSPROP_ENUMERATE),
    JS_PSG("nextSibling", MutationRecord_get<MR_NEXT>, JSPROP_ENUMERATE),
    JS_PSG("attributeName", MutationRecord_get<MR_ATTR_NAME>, JSPROP_ENUMERATE),
    JS_PSG("attributeNamespace", MutationRecord_get<MR_ATTR_NS>, JSPROP_ENUMERATE),
    JS_PSG("oldValue", MutationRecord_get<MR_OLD_VALUE>, JSPROP_ENUMERATE), JS_PS_END};

// appendChild, insertBefore and removeChild are native_nodes.h's (the insertion steps, an Attr)
static bool Node_appendChild(JSContext* cx, unsigned argc, JS::Value* vp);
static bool Node_insertBefore(JSContext* cx, unsigned argc, JS::Value* vp);
static bool Node_removeChild(JSContext* cx, unsigned argc, JS::Value* vp);
NATIVE(Node_hasChildNodes) {
  THIS_NODE;
  args.rval().setBoolean(mrt_dom_link(tJs->host, self, 1) != 0);
  return true;
}
// (native_nodes.h: an Attr is no node's descendant)
static bool Node_contains(JSContext* cx, unsigned argc, JS::Value* vp);

// ---- Element ----

NATIVE(Element_tagName) {
  THIS_NODE;
  return NodeName(cx, args, self);
}
// Element.localName: the name as stored, case kept (an SVG element's clipPath)
NATIVE(Element_localName) {
  THIS_NODE;
  std::string name = LocalName(self);
  return NewString(cx, name.data(), name.size(), args.rval());
}
// namespaceURI and prefix: the element's, or null for none
static bool ElementNamePart(JSContext* cx, JS::CallArgs& args, uint32_t self, int32_t part) {
  const char* s;
  size_t len;
  if (!mrt_dom_element_part(tJs->host, self, part, &s, &len)) {
    args.rval().setNull();
    return true;
  }
  return NewString(cx, s, len, args.rval());
}
NATIVE(Element_namespaceURI) {
  THIS_NODE;
  return ElementNamePart(cx, args, self, 0);
}
NATIVE(Element_prefix) {
  THIS_NODE;
  return ElementNamePart(cx, args, self, 1);
}

static void LowerASCII(std::string& s) {
  for (char& c : s) {
    if (c >= 'A' && c <= 'Z') c += 32;
  }
}
// The name getAttribute and the other qualified-name methods look up: lowercased only for an HTML
// element in an HTML document (Element::GetAttribute, SetAttribute, RemoveAttribute); an SVG
// element's `viewBox` keeps its case, and so does any element's in an XML document.
static void AttrNameForElement(uint32_t self, std::string& name) {
  const char* tag;
  size_t len;
  if (mrt_dom_name(tJs->host, self, &tag, &len) == 3 && IsHTMLDocument(mrt_dom_node_document(tJs->host, self))) LowerASCII(name);
}

NATIVE(Element_getAttribute) {
  THIS_NODE;
  if (!args.requireAtLeast(cx, "Element.getAttribute", 1)) return false;
  std::string name;
  if (!ArgUTF8(cx, args[0], name)) return false;
  AttrNameForElement(self, name);
  const char* s;
  size_t len;
  if (!mrt_dom_get_attr(tJs->host, self, name.data(), name.size(), &s, &len)) {
    args.rval().setNull();
    return true;
  }
  return NewString(cx, s, len, args.rval());
}
NATIVE(Element_hasAttribute) {
  THIS_NODE;
  if (!args.requireAtLeast(cx, "Element.hasAttribute", 1)) return false;
  std::string name;
  if (!ArgUTF8(cx, args[0], name)) return false;
  AttrNameForElement(self, name);
  const char* s;
  size_t len;
  args.rval().setBoolean(mrt_dom_get_attr(tJs->host, self, name.data(), name.size(), &s, &len));
  return true;
}
// The attribute's value before a change, for attributeChangedCallback.
static std::optional<std::string> OldAttr(uint32_t self, const std::string& name) {
  const char* s;
  size_t len;
  if (!mrt_dom_get_attr(tJs->host, self, name.data(), name.size(), &s, &len)) return std::nullopt;
  return std::string(s, len);
}

// The shadow trees a change of attribute `name` on `self` can reassign: the host's, for a host's
// child's `slot`; the slot's own, for a slot's `name`.
static void WatchAttrSlots(SlotChangeWatch& aWatch, uint32_t self, const std::string& name) {
  if (name == "slot") {
    if (uint32_t parent = mrt_dom_link(tJs->host, self, LINK_PARENT)) aWatch.Watch(mrt_dom_link(tJs->host, parent, LINK_SHADOW_ROOT));
  } else if (name == "name" && IsSlot(self)) {
    if (uint32_t root = ContainingShadow(self)) {
      aWatch.Watch(root);
      aWatch.mRenamedSlots.push_back({self, SlotChangeWatch::SlotName(self), mrt_dom_assigned_nodes(tJs->host, self) > 0});
    }
  }
}

static void FrameAttributeChanged(uint32_t aElement, const std::string& aName);
static void ImageSrcChanged(uint32_t aElement, bool aSameValue);
static void ImageInputTypeChanged(uint32_t aElement);
static void MediaSrcChanged(uint32_t aElement);

// The namespace ("" for none) and local name of the element's first attribute whose qualified name
// is `name`; for none, no namespace and `name` (the attribute setAttribute would add).
static std::pair<std::string, std::string> AttrKeyOf(uint32_t self, const std::string& name) {
  int32_t i = mrt_dom_attr_index(tJs->host, self, name.data(), name.size());
  if (i < 0) return {"", name};
  const char* s;
  size_t len;
  std::string ns, local = name;
  if (mrt_dom_attr_part(tJs->host, self, i, 0, &s, &len)) ns.assign(s, len);
  if (mrt_dom_attr_part(tJs->host, self, i, 2, &s, &len)) local.assign(s, len);
  return {ns, local};
}

static bool CallMrtHook(JSContext* cx, const char* aName, const JS::HandleValueArray& aArgs, JS::MutableHandleValue aRval);
static uint32_t CloneWithValues(JSContext* cx, uint32_t aNode, bool aDeep, uint32_t aDocument = 0);
// An event handler content attribute set (its value) or removed (nullopt): the window's
// __mrt.eventAttrChanged keeps the handler uncompiled, or removes it (Gecko's AfterSetAttr calling
// Element::SetEventHandler, and EventListenerManager::RemoveEventHandler). prelude.js decides
// which names and elements have one; the C++ layer passes every `on` name in no namespace.
static void EventAttrChanged(JSContext* cx, uint32_t self, const std::string& ns, const std::string& name,
                             const std::optional<std::string>& value) {
  if (!ns.empty() || name.size() <= 2 || name[0] != 'o' || name[1] != 'n') return;
  JS::RootedValueArray<3> args(cx);
  if (!Wrap(cx, self, args[0]) || !NewString(cx, name.data(), name.size(), args[1]) ||
      (value && !NewString(cx, value->data(), value->size(), args[2]))) {
    JS_ClearPendingException(cx);
    return;
  }
  if (!value) args[2].setNull();
  JS::RootedValue rval(cx);
  if (!CallMrtHook(cx, "eventAttrChanged", args, &rval)) JS_ClearPendingException(cx);
}

// Calls bridge.js's hook `aName` with a node, in the node's realm.
static void CallNodeHook(const char* aName, uint32_t aNode) {
  JSContext* cx = tJs->cx;
  JS::RootedValueArray<1> args(cx);
  JS::RootedValue rval(cx);
  if (Wrap(cx, aNode, args[0])) {
    JSAutoRealm realm(cx, &args[0].toObject());
    if (CallMrtHook(cx, aName, args, &rval)) return;
  }
  JS_ClearPendingException(cx);
}

// The popovertarget attribute was set, also to the value it had, or removed: an element set as
// popoverTargetElement is forgotten (nsGenericHTMLElement::AfterSetAttr and OnAttrSetButNotChanged).
static void PopoverTargetChanged(uint32_t aElement) { CallNodeHook("popoverTargetChanged", aElement); }

// The popover attribute was set or removed: an open popover whose kind changes is hidden, with its
// events (nsGenericHTMLElement::AfterSetPopoverAttr).
static void PopoverAttrChanged(uint32_t aElement) { CallNodeHook("popoverAttrChanged", aElement); }

// The open attribute of a dialog was set or removed (HTMLDialogElement::AfterSetAttr).
static void DialogOpenChanged(uint32_t aElement) {
  if (IsHTMLElementNamed(aElement, "dialog")) CallNodeHook("dialogOpenChanged", aElement);
}

// The hooks of a change of an attribute in no namespace: the frame's, image's and media element's loads.
// `aSameValue`: it was set to the value it had.
static void AttrChangedHooks(uint32_t self, const std::string& name, bool aSameValue) {
  if ((name == "src" || name == "srcdoc" || name == "name" || name == "loading") && !tJs->windows.empty()) FrameAttributeChanged(self, name);
  if (name == "src") ImageSrcChanged(self, aSameValue);
  if (name == "src") MediaSrcChanged(self);
  if (name == "popovertarget") PopoverTargetChanged(self);
  if (name == "popover") PopoverAttrChanged(self);
  if (name == "open" && !aSameValue) DialogOpenChanged(self);
}

// HTML's input type change steps (Gecko's HTMLInputElement::HandleTypeChange, from AfterSetAttr) for a
// change of attribute `aName` on `aElement`: made before the change, finished after it and after its
// attributeChangedCallback is queued. Nothing for another attribute or element.
//
// __mrt.inputTypeChanged (bridge.js) has the value script set, so it does the steps and returns what
// the value attribute becomes, if anything. The attribute is set here, not there: a setAttribute called
// from script would run the element's queued callbacks before this change is complete.
static bool SetAttrNS(JSContext* cx, uint32_t self, const std::string& ns, const std::optional<std::string>& prefix,
                      const std::string& local, const std::string& value);
//
// It also tells bridge.js of the attributes a range's or color's value is sanitized by
// (__mrt.inputValueAttr, before and after the change): that value depends on what it was before.
class InputTypeChange {
 public:
  InputTypeChange(uint32_t aElement, const std::string& aNamespace, const std::string& aName) {
    bool range = aName == "min" || aName == "max" || aName == "step" || aName == "value";
    bool color = aName == "alpha" || aName == "colorspace";
    if ((aName != "type" && !range && !color) || !aNamespace.empty() || mrt_dom_kind(tJs->host, aElement) != KIND_ELEMENT) return;
    const char* s;
    size_t len;
    if (mrt_dom_name(tJs->host, aElement, &s, &len) != NS_HTML || std::string_view(s, len) != "input") return;
    mInput = aElement;
    mOldType = Type();
    if (aName == "type") return;
    if (mOldType != (range ? "range" : "color")) {
      mInput = 0;
      return;
    }
    mValueAttr = aName;
    CallValueAttr(tJs->cx, true);
  }
  void Finish(JSContext* cx) {
    if (!mInput) return;
    if (!mValueAttr.empty()) return CallValueAttr(cx, false);
    std::string type = Type();
    if (type == mOldType) return;
    if (type == "image" || mOldType == "image") ImageInputTypeChanged(mInput);
    const char* s;
    size_t len;
    std::string value;
    if (mrt_dom_get_attr_ns(tJs->host, mInput, "", 0, "value", 5, &s, &len)) value.assign(s, len);
    // (an input with no value at all, as most are when script sets their type; a file input may have a
    // FileList to forget)
    if (value.empty() && mOldType != "range" && mOldType != "color" && mOldType != "file" && !(mrt_dom_form_state(tJs->host, mInput) & FORM_VALUE_DIRTY)) return;
    JS::RootedValueArray<4> args(cx);
    JS::RootedValue rval(cx);
    if (!Wrap(cx, mInput, args[0]) || !NewString(cx, mOldType.data(), mOldType.size(), args[1]) ||
        !NewString(cx, type.data(), type.size(), args[2]) || !NewString(cx, value.data(), value.size(), args[3])) {
      JS_ClearPendingException(cx);
      return;
    }
    {
      // the window whose `value` accessor the element has keeps its value, whatever document it is in now
      JSAutoRealm realm(cx, &args[0].toObject());
      if (!CallMrtHook(cx, "inputTypeChanged", args, &rval)) {
        JS_ClearPendingException(cx);
        return;
      }
    }
    if (!rval.isString()) return;
    if (!ArgDOMString(cx, rval, value) || !SetAttrNS(cx, mInput, "", std::nullopt, "value", value)) JS_ClearPendingException(cx);
  }

 private:
  void CallValueAttr(JSContext* cx, bool aBefore) const {
    JS::RootedValueArray<3> args(cx);
    JS::RootedValue rval(cx);
    args[2].setBoolean(aBefore);
    if (Wrap(cx, mInput, args[0]) && NewString(cx, mValueAttr.data(), mValueAttr.size(), args[1])) {
      JSAutoRealm realm(cx, &args[0].toObject());
      if (CallMrtHook(cx, "inputValueAttr", args, &rval)) return;
    }
    JS_ClearPendingException(cx);
  }
  // the type attribute, ASCII-lowercased; "" for none, which is the text type too
  std::string Type() const {
    const char* s;
    size_t len;
    if (!mrt_dom_get_attr_ns(tJs->host, mInput, "", 0, "type", 4, &s, &len)) return "";
    std::string type(s, len);
    for (char& c : type)
      if (c >= 'A' && c <= 'Z') c += 'a' - 'A';
    return type;
  }
  uint32_t mInput = 0;
  std::string mOldType;
  std::string mValueAttr;  // the changed attribute, "" for type
};

// DOM #concept-element-attributes-change and -append for setAttribute: the attribute is found by
// qualified name, so a namespaced one (xlink:href) can be the one that changes.
static void SetAttr(uint32_t self, const std::string& name, const std::string& value) {
  auto [ns, local] = AttrKeyOf(self, name);
  std::optional<std::string> old = OldAttr(self, name);
  SlotChangeWatch slotWatch;
  if (ns.empty()) WatchAttrSlots(slotWatch, self, local);
  InputTypeChange typeChange(self, ns, local);
  NotifyAttributeWillChange(self, ns, local);
  mrt_dom_set_attr(tJs->host, self, name.data(), name.size(), value.data(), value.size());
  slotWatch.Finish(tJs->cx);
  bool same = old == value;
  EnqueueAttributeChanged(self, ns, local, std::move(old), value);
  if (ns.empty()) AttrChangedHooks(self, local, same);
  typeChange.Finish(tJs->cx);
  EventAttrChanged(tJs->cx, self, ns, local, value);
}

// The same for setAttributeNS, with names validate-and-extract checked: false when the arena cannot
// number the namespace (a NotSupportedError is thrown).
static bool SetAttrNS(JSContext* cx, uint32_t self, const std::string& ns, const std::optional<std::string>& prefix,
                      const std::string& local, const std::string& value) {
  std::optional<std::string> old;
  const char* s;
  size_t len;
  if (mrt_dom_get_attr_ns(tJs->host, self, ns.data(), ns.size(), local.data(), local.size(), &s, &len)) old = std::string(s, len);
  SlotChangeWatch slotWatch;
  if (ns.empty()) WatchAttrSlots(slotWatch, self, local);
  InputTypeChange typeChange(self, ns, local);
  NotifyAttributeWillChange(self, ns, local);
  if (!mrt_dom_set_attr_ns(tJs->host, self, ns.data(), ns.size(), prefix.has_value(), prefix ? prefix->data() : "", prefix ? prefix->size() : 0,
                           local.data(), local.size(), value.data(), value.size())) {
    return ThrowNamedDOMException(cx, "NotSupportedError", "Too many attribute namespaces in one page");
  }
  slotWatch.Finish(cx);
  bool same = old == value;
  EnqueueAttributeChanged(self, ns, local, std::move(old), value);
  if (ns.empty()) AttrChangedHooks(self, local, same);
  typeChange.Finish(cx);
  EventAttrChanged(cx, self, ns, local, value);
  return true;
}

// The attribute name checks of DOM #valid-namespace-prefix and #valid-attribute-local-name.
static bool IsValidNamespacePrefixForAttr(const std::string& aPrefix) {
  for (char c : aPrefix) {
    if (c == 0 || c == ' ' || c == '\t' || c == '\n' || c == '\f' || c == '\r' || c == '/' || c == '>') return false;
  }
  return true;
}
static bool IsValidAttributeLocalName(const std::string& aName) {
  if (aName.empty()) return false;
  for (char c : aName) {
    if (c == 0 || c == ' ' || c == '\t' || c == '\n' || c == '\f' || c == '\r' || c == '/' || c == '=' || c == '>') return false;
  }
  return true;
}

// DOM #validate-and-extract for an attribute: the namespace ("" for null), prefix and local name of
// `qname`, or false with an InvalidCharacterError or NamespaceError thrown.
static bool ValidateAndExtractAttr(JSContext* cx, const std::string& ns, const std::string& qname, std::optional<std::string>& prefix,
                                   std::string& local) {
  static const char* kXML = "http://www.w3.org/XML/1998/namespace";
  static const char* kXMLNS = "http://www.w3.org/2000/xmlns/";
  local = qname;
  size_t colon = qname.find(':');
  if (colon != std::string::npos) {
    prefix = qname.substr(0, colon);
    local = qname.substr(colon + 1);
    if (prefix->empty() || !IsValidNamespacePrefixForAttr(*prefix)) {
      return ThrowNamedDOMException(cx, "InvalidCharacterError", "String contains an invalid character");
    }
  }
  if (!IsValidAttributeLocalName(local)) return ThrowNamedDOMException(cx, "InvalidCharacterError", "String contains an invalid character");
  bool bad = (prefix && ns.empty()) || (prefix == "xml" && ns != kXML) || ((qname == "xmlns" || prefix == "xmlns") && ns != kXMLNS) ||
             (ns == kXMLNS && qname != "xmlns" && prefix != "xmlns");
  if (bad) {
    return ThrowNamedDOMException(cx, "NamespaceError", "An attempt was made to create or change an object in a way which is incorrect with regard to namespaces");
  }
  return true;
}

// A `DOMString? namespace` argument: "" for null or undefined, and the empty string is null too
// (DOM: "If namespace is the empty string, then set it to null").
static bool NamespaceArg(JSContext* cx, JS::HandleValue v, std::string& ns) {
  ns.clear();
  return v.isNullOrUndefined() || ArgUTF8(cx, v, ns);
}

NATIVE(Element_getAttributeNS) {
  THIS_NODE;
  if (!args.requireAtLeast(cx, "Element.getAttributeNS", 2)) return false;
  std::string ns, local;
  if (!NamespaceArg(cx, args[0], ns) || !ArgUTF8(cx, args[1], local)) return false;
  const char* s;
  size_t len;
  if (!mrt_dom_get_attr_ns(tJs->host, self, ns.data(), ns.size(), local.data(), local.size(), &s, &len)) {
    args.rval().setNull();
    return true;
  }
  return NewString(cx, s, len, args.rval());
}
NATIVE(Element_hasAttributeNS) {
  THIS_NODE;
  if (!args.requireAtLeast(cx, "Element.hasAttributeNS", 2)) return false;
  std::string ns, local;
  if (!NamespaceArg(cx, args[0], ns) || !ArgUTF8(cx, args[1], local)) return false;
  const char* s;
  size_t len;
  args.rval().setBoolean(mrt_dom_get_attr_ns(tJs->host, self, ns.data(), ns.size(), local.data(), local.size(), &s, &len));
  return true;
}
NATIVE(Element_setAttributeNS) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  if (!args.requireAtLeast(cx, "Element.setAttributeNS", 3)) return false;
  std::string ns, qname, value, local;
  std::optional<std::string> prefix;
  if (!NamespaceArg(cx, args[0], ns) || !ArgUTF8(cx, args[1], qname) || !ArgDOMString(cx, args[2], value)) return false;
  if (!ValidateAndExtractAttr(cx, ns, qname, prefix, local) || !SetAttrNS(cx, self, ns, prefix, local, value)) return false;
  args.rval().setUndefined();
  return true;
}
// An Attr of the attribute (namespace, local name) loses it, keeping its value (native_attrs.h:
// Element::UnsetAttr -> nsDOMAttributeMap::DropAttribute); called before the attribute is removed.
static void DetachAttrNode(uint32_t el, const std::string& ns, const std::string& local);
// Element::RemoveAttributeNS of (namespace, local name), with its notifications; the caller holds an
// AutoCEReaction (removeAttributeNS, removeAttributeNode, NamedNodeMap's removers).
static void RemoveAttrNS(JSContext* cx, uint32_t self, const std::string& ns, const std::string& local) {
  const char* s;
  size_t len;
  if (mrt_dom_get_attr_ns(tJs->host, self, ns.data(), ns.size(), local.data(), local.size(), &s, &len)) {
    std::optional<std::string> old = std::string(s, len);
    DetachAttrNode(self, ns, local);
    SlotChangeWatch slotWatch;
    if (ns.empty()) WatchAttrSlots(slotWatch, self, local);
    InputTypeChange typeChange(self, ns, local);
    NotifyAttributeWillChange(self, ns, local);
    mrt_dom_remove_attr_ns(tJs->host, self, ns.data(), ns.size(), local.data(), local.size());
    slotWatch.Finish(cx);
    EnqueueAttributeChanged(self, ns, local, std::move(old), std::nullopt);
    if (ns.empty()) AttrChangedHooks(self, local, false);
    typeChange.Finish(cx);
    EventAttrChanged(cx, self, ns, local, std::nullopt);
  }
}
NATIVE(Element_removeAttributeNS) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  if (!args.requireAtLeast(cx, "Element.removeAttributeNS", 2)) return false;
  std::string ns, local;
  if (!NamespaceArg(cx, args[0], ns) || !ArgUTF8(cx, args[1], local)) return false;
  RemoveAttrNS(cx, self, ns, local);
  args.rval().setUndefined();
  return true;
}

// __mrtAttrAt(element, index): the attribute at `index` of the element's list as
// [namespace, prefix, localName, value] (null for no namespace or prefix), or null past the end
// (bridge.js's Attr and NamedNodeMap).
NATIVE(Global_mrtAttrAt) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t el = NodeOf(args.get(0));
  double index = args.get(1).isNumber() ? args.get(1).toNumber() : -1;
  const char* s;
  size_t len;
  if (!el || index < 0 || !mrt_dom_attr_part(tJs->host, el, uint32_t(index), 2, &s, &len)) {
    args.rval().setNull();
    return true;
  }
  JS::RootedObject arr(cx, JS::NewArrayObject(cx, 4));
  if (!arr) return false;
  JS::RootedValue v(cx);
  for (int32_t part = 0; part < 4; part++) {
    v.setNull();
    if (mrt_dom_attr_part(tJs->host, el, uint32_t(index), part, &s, &len) && !NewString(cx, s, len, &v)) return false;
    if (!JS_SetElement(cx, arr, part, v)) return false;
  }
  args.rval().setObject(*arr);
  return true;
}

// __mrtSetTarget(document, element or null): the document's target element, which :target matches
// (bridge.js's fragment scroll, HTML #scroll-to-the-fragment-identifier).
NATIVE(Global_mrtSetTarget) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (uint32_t doc = NodeOf(args.get(0))) mrt_dom_set_target(tJs->host, doc, NodeOf(args.get(1)));
  args.rval().setUndefined();
  return true;
}

// __mrtFormState(element): the arena's form state of a control (mrt_dom_form_state: the FORM_* bits
// bridge.js wrote, willValidate as 1 << 16, valueMissing as 1 << 17), -1 for anything else.
// With a second argument, for MCP's page.read, which must run no code that a page can replace, and
// for the viewer's copy:
//   1 (sample) an input's value from its value attribute (mrt_dom_default_input_value), or undefined
//   2, 4 the first and the second language a number input reads numbers in, or undefined when there is none
//   3 a document's content language (mrt_dom_content_language), "" for none
// and for bridge.js's validation messages:
//   5 the numbers in them (mrt_dom_value_limits), 6 the validity flags (mrt_dom_validity)
NATIVE(Global_mrtFormState) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t id = NodeOf(args.get(0));
  if (args.get(1).isInt32()) {
    int32_t op = args[1].toInt32();
    std::string sample;
    if (args.get(2).isString() && !ArgUTF8(cx, args.get(2), sample)) return false;
    args.rval().setUndefined();
    const char* s;
    size_t len;
    if (op == 6) {
      args.rval().setInt32(id ? mrt_dom_validity(tJs->host, id) : 0);
      return true;
    }
    if (op == 5) {
      mrt_dom_value_limits(tJs->host, id, &s, &len);
      return NewString(cx, s, len, args.rval());
    }
    if (op == 3) {
      mrt_dom_content_language(tJs->host, id, &s, &len);
      return NewString(cx, s, len, args.rval());
    }
    bool found = id && (op == 1 ? mrt_dom_default_input_value(tJs->host, id, sample.empty() ? nullptr : sample.data(), sample.size(), &s, &len)
                                : mrt_dom_number_language(tJs->host, id, op == 4 ? 1 : 0, &s, &len));
    return !found || NewString(cx, s, len, args.rval());
  }
  args.rval().setInt32(id ? mrt_dom_form_state(tJs->host, id) : -1);
  return true;
}

// __mrtSetFormState(element, mask, bits): bridge.js tells the arena what selectors need of a
// control's state when it changes it (mrt_dom_set_form_state). With a fourth argument, the control's
// dirty value, the bits are those of that (mrt_dom_set_dirty_value).
NATIVE(Global_mrtSetFormState) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t mask = 0, bits = 0;
  if (!JS::ToUint32(cx, args.get(1), &mask) || !JS::ToUint32(cx, args.get(2), &bits)) return false;
  if (uint32_t id = NodeOf(args.get(0))) {
    std::string value;
    if (args.get(3).isString()) {
      if (!ArgUTF8(cx, args[3], value)) return false;
      mrt_dom_set_dirty_value(tJs->host, id, bits, value.data(), value.size());
    } else {
      mrt_dom_set_form_state(tJs->host, id, mask, bits);
    }
    // (bridge.js keeps the value itself in a table keyed by the reflector: it must live as long as the
    // element, also when the page holds only the element, as after a reload gave it back)
    if ((mask & bits) && size_t(id) < tJs->preserved.size()) tJs->preserved[id] = 1;
  }
  args.rval().setUndefined();
  return true;
}

// What the viewer's copy needs to match :defined, :state() and the validity pseudo-classes on an
// element: [custom element state (CustomElementState), whether it is a custom control, whether
// setValidity gave it an error, its is value or "", its custom states...]. Undefined for an element
// that can never be custom.
static bool CustomElementForMirror(JSContext* cx, uint32_t aElement, JS::MutableHandleValue aResult) {
  // (forms.rs FORM_CUSTOM_ERROR, FORM_SET_VALUE_MISSING, FORM_SET_OTHER_ERRORS)
  static const uint32_t SET_ERRORS = 1 << 4 | 1 << 18 | 0xff << 19;
  aResult.setUndefined();
  int32_t state = mrt_dom_ce_state(tJs->host, aElement);
  if (state <= CE_UNCUSTOMIZED) return true;
  JS::RootedValueVector list(cx);
  JS::RootedValue v(cx);
  uint32_t form = uint32_t(mrt_dom_form_state(tJs->host, aElement));
  bool control = (form & FORM_CUSTOM_CONTROL) != 0, error = control && (form & SET_ERRORS) != 0;
  std::string is = IsValueOf(aElement);
  if (!list.append(JS::NumberValue(state)) || !list.append(JS::NumberValue(control)) || !list.append(JS::NumberValue(error)) ||
      !NewString(cx, is.data(), is.size(), &v) || !list.append(v))
    return false;
  const char* name;
  size_t len;
  for (uint32_t i = 0; mrt_dom_custom_state_at(tJs->host, aElement, i, &name, &len); i++) {
    if (!NewString(cx, name, len, &v) || !list.append(v)) return false;
  }
  JSObject* array = JS::NewArrayObject(cx, list);
  if (!array) return false;
  aResult.setObject(*array);
  return true;
}

// __mrtFormControl(op, element): what bridge.js and prelude.js ask of a form control.
//   0 its form owner, or null (mrt_dom_form_owner)
//   1 whether it is a form-associated custom element: 0 no, 1 one whose constructor has not finished
//     (it has no form owner yet), 2 yes; with no element, whether the page has any (2)
//   2 HTMLElement.attachInternals()'s checks but "attached already": throws, or undefined
//   3 its formResetCallback is due
//   4 its shadow root, open or closed, or null (ElementInternals.shadowRoot: also null for one attached
//     before the element was custom)
//   5 its reflector is preserved: a table of bridge.js keyed by it holds state the page can read
//   6 (name), 7 (name): adds or removes a custom state (ElementInternals.states)
//   8 its shadow root when that delegates focus, else null
//   9 (state): its formStateRestoreCallback is due
//  10, with no element: from now on __mrt.controlRestored is asked for each control's state
//  11, with no element: the custom controls whose state is kept, as [element, key, element, key...]
//  12 (a frame's document): its elements get their state keys (AddStateKeysOfFrame)
//  13 (document): its controls and frame elements with a state key, as [element, key, KEYED_* flags...]
//  14, with no element: the page's document is parsed (RestoreParsedControls)
//  15 script set a hidden input's value
//  16 its state key, or undefined
//  17 what the viewer's copy needs of a custom element (CustomElementForMirror), or undefined
//  18 its shadow root whatever its mode, or null: for the viewer's copy, never for the page
//  19 (text): its text is set, its first text node kept (SetTextContentReusingText); the caller has the
//     reactions scope
//  20 (type, value): whether the value is valid for that type, one of number, date, time and datetime-local
//     (the element may be null)
//  21 its language, or undefined when nothing says
//  22 its parent element in the flat tree, or null: a slot in a closed root too, so never for the page
//  23 the text of its own text children, without its child elements' (OwnText)
//  24 (document): the element that gives its title, or null (TitleElement)
//  25 (flags, value): the value of a color input for a string (mrt_dom_color_value)
//  26 the default value of an input is computed again (mrt_dom_keep_color_scheme)
//  27 whether it is a text control with an editor in use (mrt_dom_has_text_editor)
//  28 (document): its dialogs that are open but not in bridge.js's openDialogs, or undefined for none
//     (mrt_dom_unlisted_open_dialog)
NATIVE(Global_mrtFormControl) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  int op = args.get(0).isInt32() ? args[0].toInt32() : -1;
  uint32_t id = NodeOf(args.get(1));
  args.rval().setUndefined();
  if (op == 1 && !id) {
    args.rval().setInt32(tJs->ce.mControls.empty() ? 0 : 2);
    return true;
  }
  if (op == 10) {
    tJs->ce.mRestoresStates = true;
    return true;
  }
  if (op == 11) {
    JS::RootedValueVector list(cx);
    JS::RootedValue v(cx);
    for (auto& [n, control] : tJs->ce.mControls) {
      const std::string& key = control.mStateKey;
      if (key.empty()) continue;
      if (!Wrap(cx, n, &v) || !list.append(v) || !NewString(cx, key.data(), key.size(), &v) || !list.append(v)) return false;
    }
    JSObject* array = JS::NewArrayObject(cx, list);
    if (!array) return false;
    args.rval().setObject(*array);
    return true;
  }
  if (op == 14) {
    RestoreParsedControls(0);
    return true;
  }
  if (op == 20) {
    std::string type, value;
    if (!ArgUTF8(cx, args.get(2), type) || !ArgUTF8(cx, args.get(3), value)) return false;
    args.rval().setBoolean(mrt_dom_input_value_is_valid(type.data(), type.size(), value.data(), value.size()) != 0);
    return true;
  }
  if (!id) return ThrowTypeError(cx, "a form control's member was used on an object that is not an element.");
  switch (op) {
    case 0: return Wrap(cx, mrt_dom_form_owner(tJs->host, id), args.rval());
    case 12: AddStateKeysOfFrame(id); return true;
    case 13: {
      JS::RootedValueVector list(cx);
      JS::RootedValue v(cx);
      for (auto& [n, keyed] : tJs->ce.mKeyed) {
        if (keyed.mDocument != id || UncomposedDocument(n) != id) continue;
        if (!Wrap(cx, n, &v) || !list.append(v) || !NewString(cx, keyed.mStateKey.data(), keyed.mStateKey.size(), &v) || !list.append(v) ||
            !list.append(JS::NumberValue(keyed.mFlags)))
          return false;
      }
      JSObject* array = JS::NewArrayObject(cx, list);
      if (!array) return false;
      args.rval().setObject(*array);
      return true;
    }
    case 15:
    case 16: {
      auto keyed = tJs->ce.mKeyed.find(id);
      if (keyed == tJs->ce.mKeyed.end()) return true;
      if (op == 16) return NewString(cx, keyed->second.mStateKey.data(), keyed->second.mStateKey.size(), args.rval());
      keyed->second.mFlags |= KEYED_HIDDEN_SET;
      return true;
    }
    case 1: {
      int which = 0;
      if (tJs->ce.mControls.count(id)) {
        which = 2;
      } else if (CustomElementDefinition* definition = GetCustomElementDefinition(id)) {
        which = definition->mFormAssociated && definition->mLocalName == definition->mType ? 1 : 0;
      }
      args.rval().setInt32(which);
      return true;
    }
    case 2: {
      // HTMLElement::AttachInternals, steps 1 to 4 and 6
      std::string name = LocalName(id), is = IsValueOf(id);
      auto refuse = [cx](const char* format, const std::string& what) {
        ThrowNamedDOMException(cx, "NotSupportedError", format, what.c_str());
        return false;
      };
      int32_t state = mrt_dom_ce_state(tJs->host, id);
      CustomElementDefinition* definition = GetCustomElementDefinition(id);
      if (!is.empty() && is != name) return refuse("HTMLElement.attachInternals: Cannot attach ElementInternals to a customized built-in or non-custom element '%s'", name);
      if (!definition && state != CE_UNCUSTOMIZED) definition = LookupCustomElementDefinitionFor(id);
      // (Firefox 162's two messages: the second for an element that could still be upgraded)
      if (!definition && state == CE_UNCUSTOMIZED) return refuse("HTMLElement.attachInternals: Cannot attach ElementInternals to a customized built-in or non-custom element '%s'", name);
      if (!definition) return refuse("HTMLElement.attachInternals: Cannot attach ElementInternals to a non-custom element '%s'", name);
      if (definition->mDisableInternals) return refuse("HTMLElement.attachInternals: AttachInternal() to '%s' is disabled by disabledFeatures", name);
      if (state != CE_PRECUSTOMIZED && state != CE_CUSTOM) {
        return refuse("HTMLElement.attachInternals: Custom element state is not \"precustomized\" or \"custom\".%s", "");
      }
      return true;
    }
    case 3: EnqueueLifecycleCallback(ElementCallbackType::eFormReset, id, {}); return true;
    case 18: return Wrap(cx, mrt_dom_link(tJs->host, id, LINK_SHADOW_ROOT), args.rval());
    case 22: {
      uint32_t parent = mrt_dom_link(tJs->host, id, LINK_FLATTENED_PARENT);
      return Wrap(cx, parent && mrt_dom_kind(tJs->host, parent) == KIND_ELEMENT ? parent : 0, args.rval());
    }
    case 4:
    case 8: {
      uint32_t root = mrt_dom_link(tJs->host, id, LINK_SHADOW_ROOT);
      if (root && !(mrt_dom_shadow_flags(tJs->host, root) & (op == 4 ? SR_FOR_INTERNALS : SR_DELEGATES_FOCUS))) root = 0;
      return Wrap(cx, root, args.rval());
    }
    case 5:
      if (size_t(id) < tJs->preserved.size()) tJs->preserved[id] = 1;
      return true;
    case 6:
    case 7: {
      std::string name;
      if (!ArgUTF8(cx, args.get(2), name)) return false;
      mrt_dom_set_custom_state(tJs->host, id, name.data(), name.size(), op == 6);
      return true;
    }
    case 17: return CustomElementForMirror(cx, id, args.rval());
    case 19: {
      std::string text;
      if (!ArgDOMString(cx, args.get(2), text)) return false;
      SetTextContentReusingText(cx, id, text);
      ScriptChildrenChanged(cx, id);
      return true;
    }
    case 21: {
      const char* s;
      size_t len;
      return !mrt_dom_number_language(tJs->host, id, args.get(2).isInt32() ? args[2].toInt32() : 0, &s, &len) || NewString(cx, s, len, args.rval());
    }
    case 23: {
      std::string text = OwnText(id);
      return NewString(cx, text.data(), text.size(), args.rval());
    }
    case 24: return Wrap(cx, TitleElement(id), args.rval());
    case 26: mrt_dom_keep_color_scheme(tJs->host, id); return true;
    case 27: args.rval().setBoolean(id && mrt_dom_has_text_editor(tJs->host, id)); return true;
    case 28: {
      uint32_t dialog = mrt_dom_unlisted_open_dialog(tJs->host, id, 0);
      if (!dialog) return true;
      std::vector<uint32_t> dialogs;
      for (; dialog; dialog = mrt_dom_unlisted_open_dialog(tJs->host, id, uint32_t(dialogs.size()))) dialogs.push_back(dialog);
      JS::RootedValueVector list(cx);
      JS::RootedValue v(cx);
      for (uint32_t n : dialogs) {
        if (!Wrap(cx, n, &v) || !list.append(v)) return false;
      }
      JSObject* array = JS::NewArrayObject(cx, list);
      if (!array) return false;
      args.rval().setObject(*array);
      return true;
    }
    case 25: {
      std::string value;
      if (!ArgUTF8(cx, args.get(3), value)) return false;
      const char* s;
      size_t len;
      mrt_dom_color_value(tJs->host, id, args.get(2).toInt32(), value.data(), value.size(), &s, &len);
      return NewString(cx, s, len, args.rval());
    }
    case 9: {
      LifecycleCallbackArgs restored;
      restored.mState = std::make_shared<JS::PersistentRootedValue>(cx, args.get(2));
      EnqueueLifecycleCallback(ElementCallbackType::eFormStateRestore, id, std::move(restored));
      return true;
    }
  }
  return true;
}

// __mrtSelectOptions(select, index = -1): a select's options as an array; with index -2 their number,
// with an index from 0 the option there or null (mrt_dom_select_options). Of an option instead: with
// -3 its index in its select, with -4 whether it is selected.
NATIVE(Global_mrtSelectOptions) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t id = NodeOf(args.get(0));
  if (!id) return ThrowTypeError(cx, "a select's member was used on an object that is not an element.");
  int32_t index = args.get(1).isInt32() ? args[1].toInt32() : -1;
  uint32_t n = mrt_dom_select_options(tJs->host, id, index);
  if (index >= 0) return Wrap(cx, n, args.rval());
  if (index == -2 || index == -3) {
    args.rval().setNumber(n);
    return true;
  }
  if (index == -4) {
    args.rval().setBoolean(n != 0);
    return true;
  }
  // (the ids first, as in Query)
  std::vector<uint32_t> ids(n);
  for (uint32_t i = 0; i < n; i++) ids[i] = mrt_dom_result(tJs->host, i);
  JS::RootedObject arr(cx, JS::NewArrayObject(cx, n));
  if (!arr) return false;
  JS::RootedValue v(cx);
  for (uint32_t i = 0; i < n; i++) {
    if (!Wrap(cx, ids[i], &v) || !JS_SetElement(cx, arr, i, v)) return false;
  }
  args.rval().setObject(*arr);
  return true;
}

// __mrtIsRTL(element, value): whether an element's directionality is right to left (mrt_dom_is_rtl)
NATIVE(Global_mrtIsRTL) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t id = NodeOf(args.get(0));
  std::string value;
  if (!ArgDOMString(cx, args.get(1), value)) return false;
  args.rval().setBoolean(id && mrt_dom_is_rtl(tJs->host, id, value.data(), value.size()));
  return true;
}

// __mrtSetImageState(img, status, width, height): bridge.js tells layout what became of the element's
// current image request (mrt_dom_set_image_state).
NATIVE(Global_mrtSetImageState) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t status = 0, width = 0, height = 0;
  if (!JS::ToUint32(cx, args.get(1), &status) || !JS::ToUint32(cx, args.get(2), &width) || !JS::ToUint32(cx, args.get(3), &height)) return false;
  if (uint32_t id = NodeOf(args.get(0))) mrt_dom_set_image_state(tJs->host, id, status, width, height);
  args.rval().setUndefined();
  return true;
}

// Element::HasAttributes: whether the element has any attribute.
NATIVE(Element_hasAttributes) {
  THIS_NODE;
  const char* names;
  size_t len = 0;
  if (mrt_dom_kind(tJs->host, self) == KIND_ELEMENT) mrt_dom_attr_names(tJs->host, self, &names, &len);
  args.rval().setBoolean(len > 0);
  return true;
}
NATIVE(Element_setAttribute) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  if (!args.requireAtLeast(cx, "Element.setAttribute", 2)) return false;
  std::string name, value;
  if (!ArgUTF8(cx, args[0], name) || !ArgDOMString(cx, args[1], value)) return false;
  // DOM #dom-element-setattribute step 1
  if (!IsValidAttributeLocalName(name)) return ThrowNamedDOMException(cx, "InvalidCharacterError", "String contains an invalid character");
  AttrNameForElement(self, name);
  SetAttr(self, name, value);
  args.rval().setUndefined();
  return true;
}
// Element::RemoveAttribute of qualified name `name` (lowercased for an HTML element here), with its
// notifications; the caller holds an AutoCEReaction.
static void RemoveAttr(JSContext* cx, uint32_t self, std::string name) {
  AttrNameForElement(self, name);
  auto [ns, local] = AttrKeyOf(self, name);
  std::optional<std::string> old = OldAttr(self, name);
  SlotChangeWatch slotWatch;
  if (ns.empty()) WatchAttrSlots(slotWatch, self, local);
  // Element::UnsetAttr: nothing to notify when the element has no such attribute
  if (old) DetachAttrNode(self, ns, local);
  InputTypeChange typeChange(self, ns, local);
  if (old) NotifyAttributeWillChange(self, ns, local);
  mrt_dom_remove_attr(tJs->host, self, name.data(), name.size());
  slotWatch.Finish(cx);
  if (old) EnqueueAttributeChanged(self, ns, local, std::move(old), std::nullopt);
  typeChange.Finish(cx);
  if (old && ns.empty() && local == "src") ImageSrcChanged(self, false);
  if (old && ns.empty() && local == "popovertarget") PopoverTargetChanged(self);
  if (old && ns.empty() && local == "popover") PopoverAttrChanged(self);
  if (old && ns.empty() && local == "open") DialogOpenChanged(self);
  // (a removed src loads about:blank, a removed srcdoc the frame's src: LoadSrc from AfterMaybeChangeAttr)
  if (old && ns.empty() && (local == "src" || local == "name" || local == "srcdoc" || local == "loading") && !tJs->windows.empty()) FrameAttributeChanged(self, local);
  if (old) EventAttrChanged(cx, self, ns, local, std::nullopt);
}
NATIVE(Element_removeAttribute) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  if (!args.requireAtLeast(cx, "Element.removeAttribute", 1)) return false;
  std::string name;
  if (!ArgUTF8(cx, args[0], name)) return false;
  RemoveAttr(cx, self, name);
  args.rval().setUndefined();
  return true;
}

// Reflected string attributes: `id` and `className` (the class attribute).
static bool Reflect(JSContext* cx, unsigned argc, JS::Value* vp, const char* attr, bool set) {
  THIS_NODE;
  if (!set) {
    std::string value = AttrOf(self, attr).value_or("");
    return NewString(cx, value.data(), value.size(), args.rval());
  }
  AutoCEReaction ceReaction(cx);
  std::string value;
  if (!ArgDOMString(cx, args.get(0), value) || !SetAttrNS(cx, self, "", std::nullopt, attr, value)) return false;
  args.rval().setUndefined();
  return true;
}
NATIVE(Element_id) { return Reflect(cx, argc, vp, "id", false); }
NATIVE(Element_set_id) { return Reflect(cx, argc, vp, "id", true); }
NATIVE(Element_className) { return Reflect(cx, argc, vp, "class", false); }
NATIVE(Element_set_className) { return Reflect(cx, argc, vp, "class", true); }

// querySelector and querySelectorAll on elements and the document.
// CSS Syntax #input-preprocessing: U+0000 becomes U+FFFD before the selector is parsed.
static void PreprocessCSS(std::string& s) {
  for (size_t i = s.find('\0'); i != std::string::npos; i = s.find('\0', i + 3)) s.replace(i, 1, "\xEF\xBF\xBD");
}

static bool StaticNodeList(JSContext* cx, const std::vector<uint32_t>& ids, uint32_t rootNode, JS::MutableHandleValue rval);
static bool Query(JSContext* cx, unsigned argc, JS::Value* vp, bool all) {
  THIS_NODE;
  if (!args.requireAtLeast(cx, all ? "querySelectorAll" : "querySelector", 1)) return false;
  std::string sel;
  if (!ArgUTF8(cx, args[0], sel)) return false;
  PreprocessCSS(sel);
  int32_t n = mrt_dom_query(tJs->host, self, sel.data(), sel.size(), all ? 0 : 1);
  if (n < 0) {
    ThrowNamedDOMException(cx, "SyntaxError", "'%s' is not a valid selector", sel.c_str());
    return false;
  }
  if (!all) return Wrap(cx, n ? mrt_dom_result(tJs->host, 0) : 0, args.rval());
  // the ids first: wrapping can run a GC, but not script, so the result list stays as it is
  std::vector<uint32_t> ids(n);
  for (int32_t i = 0; i < n; i++) ids[i] = mrt_dom_result(tJs->host, i);
  // a static NodeList, made in its receiver's window (native_lists.h)
  return StaticNodeList(cx, ids, self, args.rval());
}
// Element.matches and Element.closest, by Stylo's selector matching on the one element (Gecko's
// Servo_SelectorList_Matches and Servo_SelectorList_Closest).
static bool MatchSelector(JSContext* cx, unsigned argc, JS::Value* vp, bool closest) {
  THIS_NODE;
  if (!args.requireAtLeast(cx, closest ? "Element.closest" : "Element.matches", 1)) return false;
  std::string sel;
  if (!ArgUTF8(cx, args[0], sel)) return false;
  PreprocessCSS(sel);
  int64_t r = mrt_dom_match(tJs->host, self, sel.data(), sel.size(), closest);
  if (r < 0) {
    ThrowNamedDOMException(cx, "SyntaxError", "'%s' is not a valid selector", sel.c_str());
    return false;
  }
  if (!closest) {
    args.rval().setBoolean(r != 0);
    return true;
  }
  return Wrap(cx, uint32_t(r), args.rval());
}
NATIVE(Element_matches) { return MatchSelector(cx, argc, vp, false); }
NATIVE(Element_closest) { return MatchSelector(cx, argc, vp, true); }

NATIVE(ParentNode_querySelector) { return Query(cx, argc, vp, false); }
NATIVE(ParentNode_querySelectorAll) { return Query(cx, argc, vp, true); }

// __mrtMirrorTake(): the nodes the viewer's copy may need again since the last call (Host::
// take_mirror_dirty, task 9caa0), or null when there were too many and the copy is to be walked whole.
NATIVE(Global_mrtMirrorTake) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  int32_t n = mrt_dom_mirror_take(tJs->host);
  if (n < 0) {
    args.rval().setNull();
    return true;
  }
  // the ids first: wrapping can run a GC, but not script, so the result list stays as it is
  std::vector<uint32_t> ids(n);
  for (int32_t i = 0; i < n; i++) ids[i] = mrt_dom_result(tJs->host, i);
  JS::RootedObject arr(cx, JS::NewArrayObject(cx, 0));
  if (!arr) return false;
  JS::RootedValue v(cx);
  uint32_t at = 0;
  for (uint32_t id : ids) {
    if (!Wrap(cx, id, &v)) return false;
    if (v.isNull()) continue;
    if (!JS_SetElement(cx, arr, at++, v)) return false;
  }
  args.rval().setObject(*arr);
  return true;
}

// Layout reads. Each one flushes style and layout on the Rust side. getBoundingClientRect: the border
// box in the document as a plain object.
static bool Box(JSContext* cx, unsigned argc, JS::Value* vp) {
  THIS_NODE;
  double b[4] = {0, 0, 0, 0};
  mrt_dom_box(tJs->host, self, b);
  JS::RootedObject r(cx, JS_NewPlainObject(cx));
  if (!r) return false;
  const char* names[] = {"x", "y", "width", "height", "left", "top", "right", "bottom"};
  double values[] = {b[0], b[1], b[2], b[3], b[0], b[1], b[0] + b[2], b[1] + b[3]};
  for (int i = 0; i < 8; i++) {
    JS::RootedValue v(cx, JS::DoubleValue(values[i]));
    if (!JS_DefineProperty(cx, r, names[i], v, JSPROP_ENUMERATE)) return false;
  }
  args.rval().setObject(*r);
  return true;
}
// __mrtBorderBox(element): its border box [x, y, width, height] in CSS px, or null when it has no
// frame (display: none, not connected): what IntersectionObserver needs to tell a zero-size box
// from no box (DOMIntersectionObserver::Intersect returns early without a primary frame).
NATIVE(Global_mrtBorderBox) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t id;
  if (!ArgNode(cx, args, 0, &id)) return false;
  double b[4] = {0, 0, 0, 0};
  if (!mrt_dom_box(tJs->host, id, b)) {
    args.rval().setNull();
    return true;
  }
  JS::RootedValueArray<4> values(cx);
  for (int i = 0; i < 4; i++) values[i].setDouble(b[i]);
  JSObject* array = JS::NewArrayObject(cx, values);
  if (!array) return false;
  args.rval().setObject(*array);
  return true;
}
// __mrtClientScroll(element): [clientWidth, clientHeight, scrollWidth, scrollHeight] as Gecko's
// Element::ClientWidth and the others give them (AppUnitsToIntCSSPixels: rounded), from the client
// area and scroll size of the element's frame; zeros without a frame. The scrolling element is
// bridge.js's (the viewport). __mrtClientScroll(element, true): the same, not rounded, for the scroll
// range.
NATIVE(Global_mrtClientScroll) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t id;
  if (!ArgNode(cx, args, 0, &id)) return false;
  double b[4] = {0, 0, 0, 0};
  mrt_dom_client_scroll(tJs->host, id, b);
  JS::RootedValueArray<4> values(cx);
  bool exact = JS::ToBoolean(args.get(1));
  for (int i = 0; i < 4; i++) {
    if (exact) values[i].setDouble(b[i]);
    else values[i].setInt32(int32_t(b[i] + 0.5));
  }
  JSObject* array = JS::NewArrayObject(cx, values);
  if (!array) return false;
  args.rval().setObject(*array);
  return true;
}
// __mrtRootScroll(x, y): the page document's root scroll offset in CSS px, which the next layout
// read flushes with (Host::set_root_scroll)
NATIVE(Global_mrtRootScroll) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  double x = 0, y = 0;
  if (!JS::ToNumber(cx, args.get(0), &x) || !JS::ToNumber(cx, args.get(1), &y)) return false;
  mrt_dom_set_root_scroll(tJs->host, x, y);
  args.rval().setUndefined();
  return true;
}
// __mrtElementScroll(element, x, y): an element scroll container's scroll offset in CSS px, which
// the next layout read flushes with (Host::set_element_scroll); 0, 0 when it is not scrolled
NATIVE(Global_mrtElementScroll) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t id;
  if (!ArgNode(cx, args, 0, &id)) return false;
  double x = 0, y = 0;
  if (!JS::ToNumber(cx, args.get(1), &x) || !JS::ToNumber(cx, args.get(2), &y)) return false;
  mrt_dom_set_element_scroll(tJs->host, id, x, y);
  args.rval().setUndefined();
  return true;
}
// __mrtScrollAdjustments(flush): the offsets layout moved since the last call (scroll anchoring, GAPS
// B429, or a scroll range that got shorter, B532), as a flat array [element or null for the root, x, y,
// the axes clamped to the range (1: x, 2: y), ...] in CSS px, or null when nothing moved; with
// flush the page's layout is flushed first (Host::take_scroll_adjustments).
NATIVE(Global_mrtScrollAdjustments) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  int32_t flush = JS::ToBoolean(args.get(0)) ? 1 : 0;
  uint32_t ids[16];
  double xy[32];
  int32_t clamped[16];
  JS::RootedValueVector values(cx);
  for (;;) {
    size_t n = mrt_dom_scroll_adjustments(tJs->host, flush, ids, xy, clamped, 16);
    flush = 0;
    if (!n) break;
    for (size_t i = 0; i < n; i++) {
      JS::RootedValue v(cx);
      if (ids[i] == 0) v.setNull();
      else if (!Wrap(cx, ids[i], &v)) return false;
      if (!values.append(v) || !values.append(JS::DoubleValue(xy[2 * i])) || !values.append(JS::DoubleValue(xy[2 * i + 1])) ||
          !values.append(JS::Int32Value(clamped[i])))
        return false;
    }
  }
  if (values.empty()) {
    args.rval().setNull();
    return true;
  }
  JSObject* array = JS::NewArrayObject(cx, values);
  if (!array) return false;
  args.rval().setObject(*array);
  return true;
}
// __mrtViewport(document): [width, height] of the document's viewport in CSS px, or null when it has
// none (a frame element without a frame): nsGlobalWindowOuter::GetInnerSize's visible area. A frame's
// is its frame element's content box: its parent's layout is flushed first.
NATIVE(Global_mrtViewport) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t id;
  if (!ArgNode(cx, args, 0, &id)) return false;
  int32_t size[2] = {0, 0};
  if (!mrt_dom_viewport(tJs->host, id, size)) {
    args.rval().setNull();
    return true;
  }
  JS::RootedValueArray<2> values(cx);
  values[0].setInt32(size[0]);
  values[1].setInt32(size[1]);
  JSObject* array = JS::NewArrayObject(cx, values);
  if (!array) return false;
  args.rval().setObject(*array);
  return true;
}
// __mrtPrefersDark(node): whether the document prefers a dark color scheme, or for a frame element,
// whether it makes its document prefer one: null when it has no frame. The parent's layout is flushed
// first, as for __mrtViewport.
NATIVE(Global_mrtPrefersDark) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t id;
  if (!ArgNode(cx, args, 0, &id)) return false;
  int32_t dark = mrt_dom_prefers_dark(tJs->host, id);
  if (dark < 0) args.rval().setNull();
  else args.rval().setBoolean(dark != 0);
  return true;
}
// __mrtMediaMatches(document, query): whether the media query list matches in the document, as @media
// does there. The parent's layout is flushed first, as for __mrtViewport.
NATIVE(Global_mrtMediaMatches) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t id;
  std::string query;
  if (!ArgNode(cx, args, 0, &id) || !ArgUTF8(cx, args.get(1), query)) return false;
  args.rval().setBoolean(mrt_dom_media_matches(tJs->host, id, query.data(), query.size()));
  return true;
}
// __mrtMediaText(query): the media query list as Stylo serializes it. Flushes nothing.
NATIVE(Global_mrtMediaText) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  std::string query;
  if (!ArgUTF8(cx, args.get(0), query)) return false;
  const char* out = nullptr;
  size_t len = 0;
  mrt_media_text(query.data(), query.size(), &out, &len);
  return NewString(cx, out, len, args.rval());
}
// __mrtSetScreenSize(width, height): the screen's size in CSS px, for device-width and device-height.
NATIVE(Global_mrtSetScreenSize) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  int32_t width, height;
  if (!JS::ToInt32(cx, args.get(0), &width) || !JS::ToInt32(cx, args.get(1), &height)) return false;
  mrt_set_screen_size(width, height);
  args.rval().setUndefined();
  return true;
}
// __mrtResizeBoxes(elements, flush): for each element, what a ResizeObserver reads of it: 11 numbers
// each in one flat array (has a frame, border-box inline and block size, content-box inline and block
// size, device-pixel content-box inline and block size, contentRect x, y, width, height; see
// PresShellFrames::ResizeObserverBoxes). With flush, its document's layout is flushed first; without,
// the frames are read as the last flush left them (ResizeObserver's broadcast flushes nothing).
NATIVE(Global_mrtResizeBoxes) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!args.get(0).isObject()) {
    ThrowTypeError(cx, "__mrtResizeBoxes takes an array of elements");
    return false;
  }
  JS::RootedObject list(cx, &args[0].toObject());
  uint32_t n;
  if (!JS::GetArrayLength(cx, list, &n)) return false;
  std::vector<uint32_t> ids(n);
  for (uint32_t i = 0; i < n; i++) {
    JS::RootedValue item(cx);
    if (!JS_GetElement(cx, list, i, &item)) return false;
    ids[i] = NodeOf(item);
  }
  std::vector<double> out(size_t(n) * 11, 0.0);
  if (n) mrt_dom_resize_boxes(tJs->host, ids.data(), n, JS::ToBoolean(args.get(1)), out.data());
  JS::RootedValueVector values(cx);
  if (!values.reserve(out.size())) return false;
  for (double v : out) values.infallibleAppend(JS::DoubleValue(v));
  JSObject* array = JS::NewArrayObject(cx, values);
  if (!array) return false;
  args.rval().setObject(*array);
  return true;
}
// __mrtIntersections(owner, root, margins, targets): what an IntersectionObserver's update computes
// for each target (DOMIntersectionObserver::ComputeInput and Intersect), 14 numbers each in one flat
// array, in app units: computed (0: Intersect returned early), rootBounds x, y, width, height, the
// target's rectangle, intersects, the intersection rectangle. owner is the observer's document, root
// null for the implicit root or an element or document; margins the rootMargin then the scrollMargin
// (top, right, bottom, left, each a value and 1 for a percentage). Layout is flushed first.
NATIVE(Global_mrtIntersections) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!args.get(2).isObject() || !args.get(3).isObject()) {
    ThrowTypeError(cx, "__mrtIntersections takes margins and an array of elements");
    return false;
  }
  uint32_t owner = NodeOf(args.get(0)), root = NodeOf(args.get(1));
  JS::RootedObject marginList(cx, &args[2].toObject()), list(cx, &args[3].toObject());
  double margins[16] = {0};
  for (uint32_t i = 0; i < 16; i++) {
    JS::RootedValue item(cx);
    if (!JS_GetElement(cx, marginList, i, &item)) return false;
    if (!JS::ToNumber(cx, item, &margins[i])) return false;
  }
  uint32_t n;
  if (!JS::GetArrayLength(cx, list, &n)) return false;
  std::vector<uint32_t> ids(n);
  for (uint32_t i = 0; i < n; i++) {
    JS::RootedValue item(cx);
    if (!JS_GetElement(cx, list, i, &item)) return false;
    ids[i] = NodeOf(item);
  }
  std::vector<double> out(size_t(n) * 14, 0.0);
  if (n) mrt_dom_intersections(tJs->host, owner, root, margins, ids.data(), n, out.data());
  JS::RootedValueVector values(cx);
  if (!values.reserve(out.size())) return false;
  for (double v : out) values.infallibleAppend(JS::DoubleValue(v));
  JSObject* array = JS::NewArrayObject(cx, values);
  if (!array) return false;
  args.rval().setObject(*array);
  return true;
}
// __mrtNodesFromPoint(root, x, y, multiple): the elements under (x, y), in CSS px floats, of root, a
// document or a shadow root, the topmost first: elementsFromPoint's list, or with multiple false
// elementFromPoint's element alone (DocumentOrShadowRoot's QueryNodesFromPoint; Host::nodes_from_point).
// Layout is flushed first.
NATIVE(Global_mrtNodesFromPoint) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t root = NodeOf(args.get(0));
  double x, y;
  if (!JS::ToNumber(cx, args.get(1), &x) || !JS::ToNumber(cx, args.get(2), &y)) return false;
  int multiple = JS::ToBoolean(args.get(3)) ? 1 : 0;
  std::vector<uint32_t> ids(64);
  size_t n = root ? mrt_dom_nodes_from_point(tJs->host, root, float(x), float(y), multiple, ids.data(), ids.size()) : 0;
  if (n > ids.size()) {
    ids.resize(n);
    n = mrt_dom_nodes_from_point(tJs->host, root, float(x), float(y), multiple, ids.data(), ids.size());
    if (n > ids.size()) n = ids.size();
  }
  JS::RootedValueVector values(cx);
  if (!values.reserve(n)) return false;
  for (size_t i = 0; i < n; i++) {
    JS::RootedValue v(cx);
    if (!Wrap(cx, ids[i], &v)) return false;
    values.infallibleAppend(v);
  }
  JSObject* array = JS::NewArrayObject(cx, values);
  if (!array) return false;
  args.rval().setObject(*array);
  return true;
}
// __mrtInnerText(element): the element's innerText (nsGenericHTMLElement::GetInnerText;
// Host::inner_text). Layout is flushed first.
NATIVE(Global_mrtInnerText) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t id = 0;
  if (!ArgNode(cx, args, 0, &id)) return false;
  const char* out = nullptr;
  size_t len = 0;
  mrt_dom_inner_text(tJs->host, id, &out, &len);
  return NewString(cx, out, len, args.rval());
}
static void CallWindowHook(JSContext* cx, JS::HandleObject global, const char* name, const JS::HandleValueArray& args);
// __mrtRefresh(op): the refresh tick for the frames (bridge.js). 0: whether step 3 has work; 1: the
// DOM's generation; 2: the documents that have frames flushed (the tick's layout phase); 3: the resize
// steps, each resized document's window gets its __mrt.fireResize() (PresShell::RunResizeSteps), in
// the order the sizes changed, then each document whose size or preferred color scheme changed
// evaluates its media query lists (__mrt.mediaChanged()); returns how many resized; 4: the new frame documents given their first size;
// 5: the generation of the tree and its attributes, which a control's form state does not move;
// 6: that of the tree alone, which an attribute does not move either; 64 plus a set of attributes: that
// of the tree and those attributes (native_lists.h's ListDepends).
NATIVE(Global_mrtRefresh) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  int32_t op = args.get(0).isNumber() ? int32_t(args.get(0).toNumber()) : -1;
  if (op != 3) {
    double r = mrt_dom_refresh(tJs->host, op, nullptr, 0);
    if (op == 0) args.rval().setBoolean(r != 0);
    else if (op == 1 || op == 5 || op == 6 || op >= 64) args.rval().setNumber(r);
    else args.rval().setUndefined();
    return true;
  }
  auto callEach = [&](int32_t take, const char* hook) {
    std::vector<uint32_t> docs(64);
    size_t n = size_t(mrt_dom_refresh(tJs->host, take, docs.data(), docs.size()));
    docs.resize(n);
    for (uint32_t doc : docs) {
      JS::RootedObject global(cx, WindowGlobalForDoc(doc));
      MrtJs::FrameWindow* w = global ? FrameWindowOf(global) : nullptr;
      if (global && (!w || (!w->closed && w->doc == doc))) CallWindowHook(cx, global, hook, JS::HandleValueArray::empty());
    }
    return n;
  };
  size_t resized = callEach(3, "fireResize");
  callEach(7, "mediaChanged");
  args.rval().setInt32(int32_t(resized));
  return true;
}
static std::vector<MrtJs::FrameWindow*> ChildWindows(uint32_t aDoc);
// The documents of window `aDoc` and of the open frame windows under it, each after its parent.
static void WindowTree(uint32_t aDoc, std::vector<uint32_t>& aOut) {
  aOut.push_back(aDoc);
  for (MrtJs::FrameWindow* w : ChildWindows(aDoc)) WindowTree(w->doc, aOut);
}
// __mrtEachWindow(name): `__mrt.<name>()` of every open window of the runtime, in the order of
// Gecko's pre-order walk of the browsing contexts (BrowsingContext::PreOrderWalk, which a tab's
// activeness change takes): the page's window, each frame's after its parent's, then the other root
// windows (frames of this site whose parents run elsewhere) the same way.
NATIVE(Global_mrtEachWindow) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedString str(cx, JS::ToString(cx, args.get(0)));
  if (!str) return false;
  JS::UniqueChars name = JS_EncodeStringToUTF8(cx, str);
  if (!name) return false;
  // the documents first: a hook may open or close a window
  std::vector<uint32_t> docs;
  // (the main window closed, __mrtWindows 15: none of its)
  MrtJs::FrameWindow* main = FrameWindowOf(*tJs->global);
  if (!main || !main->closed) WindowTree(1, docs);
  for (auto& w : tJs->windows)
    if (w.frame == 0 && !w.closed) WindowTree(w.doc, docs);
  for (uint32_t doc : docs) {
    JS::RootedObject global(cx, WindowGlobalForDoc(doc));
    if (global) CallWindowHook(cx, global, name.get(), JS::HandleValueArray::empty());
  }
  args.rval().setUndefined();
  return true;
}
// HTMLElement's offset members (Element::GetOffsetRect): each flushes layout and asks the layout
// thread; offsetParent is null without a frame or offset parent, the others 0 without a frame.
static bool OffsetRect(JSContext* cx, unsigned argc, JS::Value* vp, int which) {
  THIS_NODE;
  int32_t rect[4] = {0, 0, 0, 0};
  uint32_t parent = mrt_dom_offset_rect(tJs->host, self, rect);
  if (which < 0) {
    if (!parent) {
      args.rval().setNull();
      return true;
    }
    return Wrap(cx, parent, args.rval());
  }
  args.rval().setInt32(rect[which]);
  return true;
}
NATIVE(Element_offsetParent) { return OffsetRect(cx, argc, vp, -1); }
NATIVE(Element_offsetLeft) { return OffsetRect(cx, argc, vp, 0); }
NATIVE(Element_offsetTop) { return OffsetRect(cx, argc, vp, 1); }
NATIVE(Element_offsetWidth) { return OffsetRect(cx, argc, vp, 2); }
NATIVE(Element_offsetHeight) { return OffsetRect(cx, argc, vp, 3); }
NATIVE(Element_getBoundingClientRect) { return Box(cx, argc, vp); }

// ---- CharacterData ----

NATIVE(CharacterData_length) {
  THIS_NODE;
  const char* s;
  size_t len;
  mrt_dom_text_content(tJs->host, self, &s, &len);
  JS::RootedValue str(cx);
  if (!NewString(cx, s, len, &str)) return false;
  args.rval().setInt32(int32_t(JS::GetStringLength(str.toString())));
  return true;
}

// ---- Document ----

// The document's element, or the first HTML child element named `tag` (or `alt`, when given: the
// body is a <body> or a <frameset>, Document::GetBody) of the document element when that is an HTML
// <html> (Document::GetHtmlElement; null under any other root).
static bool DocumentChild(JSContext* cx, unsigned argc, JS::Value* vp, const char* tag, const char* alt = nullptr) {
  THIS_NODE;
  uint32_t html = mrt_dom_link(tJs->host, self, 1);
  while (html && mrt_dom_kind(tJs->host, html) != KIND_ELEMENT) html = mrt_dom_link(tJs->host, html, 3);
  if (!tag) return Wrap(cx, html, args.rval());
  if (html) {
    const char* s;
    size_t len;
    if (mrt_dom_name(tJs->host, html, &s, &len) != NS_HTML || std::string_view(s, len) != "html") html = 0;
  }
  uint32_t c = html ? mrt_dom_link(tJs->host, html, 1) : 0;
  for (; c; c = mrt_dom_link(tJs->host, c, 3)) {
    const char* s;
    size_t len;
    if (mrt_dom_kind(tJs->host, c) == KIND_ELEMENT && mrt_dom_name(tJs->host, c, &s, &len) == NS_HTML &&
        ((len == strlen(tag) && !memcmp(s, tag, len)) || (alt && len == strlen(alt) && !memcmp(s, alt, len)))) {
      break;
    }
  }
  return Wrap(cx, c, args.rval());
}
NATIVE(Document_documentElement) { return DocumentChild(cx, argc, vp, nullptr); }
NATIVE(Document_body) { return DocumentChild(cx, argc, vp, "body", "frameset"); }
NATIVE(Document_head) { return DocumentChild(cx, argc, vp, "head"); }
// Document::GetDoctype: the first child that is a DocumentType, or null.
NATIVE(Document_doctype) {
  THIS_NODE;
  uint32_t c = mrt_dom_link(tJs->host, self, 1);
  while (c && mrt_dom_kind(tJs->host, c) != KIND_DOCTYPE) c = mrt_dom_link(tJs->host, c, 3);
  return Wrap(cx, c, args.rval());
}
// Document::GetCompatMode: "BackCompat" in quirks mode, "CSS1Compat" otherwise (limited quirks too).
NATIVE(Document_compatMode) {
  THIS_NODE;
  const char* mode = mrt_dom_document_mode(tJs->host, self) == 2 ? "BackCompat" : "CSS1Compat";
  return NewString(cx, mode, strlen(mode), args.rval());
}
// DocumentType.name (as the parser lowercased it, or as createDocumentType was given it),
// publicId and systemId. ProcessingInstruction.target is its name too.
NATIVE(DocumentType_name) {
  THIS_NODE;
  const char* s;
  size_t len;
  mrt_dom_name(tJs->host, self, &s, &len);
  return NewString(cx, s, len, args.rval());
}
static bool DoctypeId(JSContext* cx, unsigned argc, JS::Value* vp, int which) {
  THIS_NODE;
  const char* s;
  size_t len;
  mrt_dom_doctype_id(tJs->host, self, which, &s, &len);
  return NewString(cx, s, len, args.rval());
}
NATIVE(DocumentType_publicId) { return DoctypeId(cx, argc, vp, 0); }
NATIVE(DocumentType_systemId) { return DoctypeId(cx, argc, vp, 1); }

// A Uint8Array's bytes copied into `out` (a GC may move a small array's inline data); false for any
// other value.
static bool CopyUint8Array(JS::HandleValue v, std::vector<uint8_t>& out) {
  if (!v.isObject()) return false;
  JS::AutoCheckCannotGC nogc;
  JSObject* array = JS::Uint8Array::unwrap(&v.toObject()).asObject();
  if (!array) return false;
  size_t length;
  bool shared;
  uint8_t* data;
  js::GetUint8ArrayLengthAndData(array, &length, &shared, &data);
  out.assign(data, data + length);
  return true;
}

// Document.contentType (DOM #concept-document-content-type): the CT_* bits' type, or a loaded
// image, text or media document's own (mrt_dom::Dom::content_type).
NATIVE(Document_contentType) {
  THIS_NODE;
  const char* s;
  size_t len;
  mrt_dom_document_content_type(tJs->host, self, &s, &len);
  return NewString(cx, s, len, args.rval());
}
// Document.characterSet, and its aliases charset and inputEncoding (DOM #dom-document-characterset):
// the encoding's name, UTF-8 unless the document was decoded from another (B282).
NATIVE(Document_characterSet) {
  THIS_NODE;
  const char* s;
  size_t len;
  mrt_dom_document_charset(tJs->host, self, &s, &len);
  return NewString(cx, s, len, args.rval());
}
// __mrtEncode(op, label, text): text as a form's submission sends it (mrt_dom::encoding):
//   0 the name of the encoding `label` gives a submission, "" for none
//   1 text in that encoding, one character per byte, a character outside it as &#N;
//   2 text, a URL's query, percent-encoded in it
NATIVE(Global_mrtEncode) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  std::string label, text;
  if (!ArgDOMString(cx, args.get(1), label) || (args.length() > 2 && !ArgDOMString(cx, args[2], text))) return false;
  const char* s;
  size_t len;
  mrt_dom_encode_text(args.get(0).isInt32() ? args[0].toInt32() : 0, label.data(), label.size(), text.data(), text.size(), &s, &len);
  return NewString(cx, s, len, args.rval());
}

// ---- base64 and UTF-8 (window.btoa and atob, TextEncoder) ----

static constexpr char kBase64Alphabet[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
// each character's value; 255 for one outside the alphabet
struct Base64DecodeTable {
  uint8_t mValues[256];
  constexpr Base64DecodeTable() : mValues() {
    for (int i = 0; i < 256; i++) mValues[i] = 255;
    for (int i = 0; i < 64; i++) mValues[uint8_t(kBase64Alphabet[i])] = uint8_t(i);
  }
};
static constexpr Base64DecodeTable kBase64Decode;

using Latin1Buffer = js::UniquePtr<JS::Latin1Char[], JS::FreePolicy>;

// `aLength` characters as base64 into `aOut` (4 for each 3 begun); false when one is over U+00FF.
template <typename CharT>
static bool EncodeBase64(const CharT* aText, size_t aLength, JS::Latin1Char* aOut) {
  // (all of them ORed together: a check for each would slow the loop down)
  uint32_t seen = 0;
  size_t i = 0;
  for (; i + 3 <= aLength; i += 3) {
    uint32_t a = aText[i], b = aText[i + 1], c = aText[i + 2];
    seen |= a | b | c;
    uint32_t n = ((a & 255) << 16) | ((b & 255) << 8) | (c & 255);
    *aOut++ = kBase64Alphabet[n >> 18];
    *aOut++ = kBase64Alphabet[(n >> 12) & 63];
    *aOut++ = kBase64Alphabet[(n >> 6) & 63];
    *aOut++ = kBase64Alphabet[n & 63];
  }
  if (i < aLength) {
    bool two = i + 1 < aLength;
    uint32_t a = aText[i], b = two ? aText[i + 1] : 0;
    seen |= a | b;
    uint32_t n = ((a & 255) << 16) | ((b & 255) << 8);
    *aOut++ = kBase64Alphabet[n >> 18];
    *aOut++ = kBase64Alphabet[(n >> 12) & 63];
    *aOut++ = two ? kBase64Alphabet[(n >> 6) & 63] : '=';
    *aOut++ = '=';
  }
  return seen < 256;
}

// The bytes of base64 text into `aOut`, one character each, and their count (nsContentUtils::Atob and
// Base64.cpp's Base64DecodeHelper, the HTML standard's forgiving-base64 decode): ASCII whitespace is
// skipped, one or two '=' may end a text whose length is then a multiple of 4, and the bits left over
// at the end are dropped. False for anything else.
template <typename CharT>
static bool DecodeBase64(const CharT* aText, size_t aLength, JS::Latin1Char* aOut, size_t* aOutLength) {
  JS::Latin1Char* out = aOut;
  uint32_t bits = 0;
  size_t digits = 0, pads = 0;
  for (size_t i = 0; i < aLength; i++) {
    uint32_t c = aText[i];
    uint8_t value = c < 256 ? kBase64Decode.mValues[c] : 255;
    if (value == 255) {
      if (c == ' ' || c == '\t' || c == '\n' || c == '\f' || c == '\r') continue;
      if (c != '=' || ++pads > 2) return false;
      continue;
    }
    if (pads) return false;
    bits = (bits << 6) | value;
    if ((++digits & 3) == 0) {
      *out++ = JS::Latin1Char(bits >> 16);
      *out++ = JS::Latin1Char(bits >> 8);
      *out++ = JS::Latin1Char(bits);
    }
  }
  if (pads && (digits + pads) % 4 != 0) return false;
  switch (digits & 3) {
    case 1:
      return false;
    case 2:
      *out++ = JS::Latin1Char(bits >> 4);
      break;
    case 3:
      *out++ = JS::Latin1Char(bits >> 10);
      *out++ = JS::Latin1Char(bits >> 2);
      break;
  }
  *aOutLength = out - aOut;
  return true;
}

// What btoa and atob share: the argument as a string, `aConvert(chars, length, out, &outLength)` run on
// its characters with room for `aRoom(length)`, and the result as a string.
template <typename Room, typename Convert>
static bool ConvertBase64(JSContext* cx, const JS::CallArgs& args, const char* aName, Room aRoom, Convert aConvert) {
  if (args.length() < 1) {
    return ThrowTypeError(cx, "%s.%s: At least 1 argument required, but only 0 passed", tJs->worker ? "WorkerGlobalScope" : "Window", aName);
  }
  JS::RootedString str(cx, JS::ToString(cx, args[0]));
  if (!str) return false;
  JSLinearString* linear = JS_EnsureLinearString(cx, str);
  if (!linear) return false;
  size_t length = JS::GetLinearStringLength(linear), outLength = 0;
  Latin1Buffer out(js_pod_malloc<JS::Latin1Char>(aRoom(length) + 1));
  if (!out) {
    JS_ReportOutOfMemory(cx);
    return false;
  }
  bool ok;
  {
    JS::AutoCheckCannotGC nogc;
    ok = JS::LinearStringHasLatin1Chars(linear) ? aConvert(JS::GetLatin1LinearStringChars(nogc, linear), length, out.get(), &outLength)
                                                : aConvert(JS::GetTwoByteLinearStringChars(nogc, linear), length, out.get(), &outLength);
  }
  if (!ok) return ThrowNamedDOMException(cx, "InvalidCharacterError", "String contains an invalid character");
  JSString* result = JS_NewLatin1String(cx, std::move(out), outLength);
  if (!result) return false;
  args.rval().setString(result);
  return true;
}

// btoa and atob of a window or a worker; bridge.js puts them in place.
NATIVE(Global_mrtBtoa) {
  return ConvertBase64(cx, JS::CallArgsFromVp(argc, vp), "btoa", [](size_t n) { return (n + 2) / 3 * 4; },
                       [](const auto* aText, size_t aLength, JS::Latin1Char* aOut, size_t* aOutLength) {
                         *aOutLength = (aLength + 2) / 3 * 4;
                         return EncodeBase64(aText, aLength, aOut);
                       });
}
NATIVE(Global_mrtAtob) {
  return ConvertBase64(cx, JS::CallArgsFromVp(argc, vp), "atob", [](size_t n) { return n / 4 * 3 + 2; },
                       [](const auto* aText, size_t aLength, JS::Latin1Char* aOut, size_t* aOutLength) {
                         return DecodeBase64(aText, aLength, aOut, aOutLength);
                       });
}

// __mrtEncodeUTF8(text): a new Uint8Array of the text's UTF-8, a lone surrogate as U+FFFD
// (TextEncoder::Encode). __mrtEncodeUTF8(text, dest): as many whole characters as fit written into the
// Uint8Array `dest`, and {read, written} (TextEncoder::EncodeInto).
NATIVE(Global_mrtEncodeUTF8) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedString str(cx, JS::ToString(cx, args.get(0)));
  if (!str) return false;
  if (args.length() > 1) {
    // (made linear first: the conversion of a rope could collect)
    if (!JS_EnsureLinearString(cx, str)) return false;
    JSObject* dest = args[1].isObject() ? JS::Uint8Array::unwrap(&args[1].toObject()).asObject() : nullptr;
    if (!dest) return ThrowTypeError(cx, "__mrtEncodeUTF8: dest must be a Uint8Array");
    mozilla::Maybe<std::tuple<size_t, size_t>> done;
    {
      JS::AutoCheckCannotGC nogc;
      size_t length;
      bool shared;
      uint8_t* data;
      js::GetUint8ArrayLengthAndData(dest, &length, &shared, &data);
      done = JS_EncodeStringToUTF8BufferPartial(cx, str, mozilla::Span<char>(reinterpret_cast<char*>(data), length));
    }
    if (!done) {
      JS_ReportOutOfMemory(cx);
      return false;
    }
    JS::RootedObject result(cx, JS_NewPlainObject(cx));
    if (!result || !JS_DefineProperty(cx, result, "read", double(std::get<0>(*done)), JSPROP_ENUMERATE) ||
        !JS_DefineProperty(cx, result, "written", double(std::get<1>(*done)), JSPROP_ENUMERATE)) {
      return false;
    }
    args.rval().setObject(*result);
    return true;
  }
  JSLinearString* linear = JS_EnsureLinearString(cx, str);
  if (!linear) return false;
  size_t length = JS::GetDeflatedUTF8StringLength(linear);
  JSObject* bytes = JS_NewUint8Array(cx, length);
  if (!bytes) return false;
  {
    JS::AutoCheckCannotGC nogc;
    bool shared;
    uint8_t* data;
    size_t room;
    js::GetUint8ArrayLengthAndData(bytes, &room, &shared, &data);
    // (`str` is linear since JS_EnsureLinearString; the allocation may have moved it)
    JS::DeflateStringToUTF8Buffer(JS_ASSERT_STRING_IS_LINEAR(str), mozilla::Span<char>(reinterpret_cast<char*>(data), room));
  }
  args.rval().setObject(*bytes);
  return true;
}

// UTF-8 decoded for __mrtDecodeUTF8: the characters, in one of the two buffers, before they are a string.
struct DecodedUTF8 {
  Latin1Buffer mLatin1;            // text without a character above U+00FF, which the engine keeps so
  JS::UniqueTwoByteChars mTwoByte;  // any other text
  size_t mLength = 0;
  bool mMalformed = false;  // no text: `fatal`, and a malformed sequence

  // Decodes `aBytes`, which is not empty. False when out of memory. Cannot collect.
  bool Decode(const uint8_t* aBytes, size_t aLength, bool aFatal) {
    if (mrt_utf8_is_latin1(aBytes, aLength)) {
      mLatin1.reset(js_pod_malloc<JS::Latin1Char>(aLength));
      if (!mLatin1) return false;
      mLength = mrt_utf8_to_latin1(aBytes, aLength, mLatin1.get());
      return true;
    }
    mTwoByte.reset(js_pod_malloc<char16_t>(aLength + 1));
    if (!mTwoByte) return false;
    mLength = mrt_utf8_to_utf16(aBytes, aLength, mTwoByte.get(), aFatal);
    if (mLength == SIZE_MAX) {
      mMalformed = true;
      return true;
    }
    // (the string keeps the buffer, which is up to three times as long as the text)
    if (char16_t* fitting = js_pod_realloc(mTwoByte.get(), aLength + 1, mLength)) {
      (void)mTwoByte.release();
      mTwoByte.reset(fitting);
    }
    return true;
  }
};

// __mrtDecodeUTF8(bytes, fatal, pending): the text of a Uint8Array, a BOM kept and each malformed
// sequence as U+FFFD, or null for a malformed one when `fatal` (TextDecoderCommon::DecodeNative). With an
// array `pending`, a character unfinished at the end is no error: its bytes are added to the array.
NATIVE(Global_mrtDecodeUTF8) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* bytes = args.get(0).isObject() ? JS::Uint8Array::unwrap(&args[0].toObject()).asObject() : nullptr;
  if (!bytes) return ThrowTypeError(cx, "__mrtDecodeUTF8: bytes must be a Uint8Array");
  bool fatal = JS::ToBoolean(args.get(1)), streams = args.get(2).isObject();
  DecodedUTF8 text;
  uint8_t rest[3];
  size_t unfinished = 0;
  bool shared, ok = true;
  {
    JS::AutoCheckCannotGC nogc;
    size_t length;
    uint8_t* data;
    js::GetUint8ArrayLengthAndData(bytes, &length, &shared, &data);
    // (another thread could write to shared bytes while they are decoded; prelude.js refuses them too)
    if (shared) length = 0;
    if (streams && length) {
      unfinished = mrt_utf8_unfinished(data, length);
      length -= unfinished;
      memcpy(rest, data + length, unfinished);
    }
    if (length) ok = text.Decode(data, length, fatal);
  }
  if (shared) return ThrowTypeError(cx, "__mrtDecodeUTF8: bytes must not be shared");
  if (!ok) {
    JS_ReportOutOfMemory(cx);
    return false;
  }
  if (text.mMalformed) {
    args.rval().setNull();
    return true;
  }
  if (unfinished) {
    JS::RootedObject pending(cx, &args[2].toObject());
    uint32_t at;
    if (!JS::GetArrayLength(cx, pending, &at)) return false;
    for (size_t i = 0; i < unfinished; i++) {
      if (!JS_DefineElement(cx, pending, at + i, uint32_t(rest[i]), JSPROP_ENUMERATE)) return false;
    }
  }
  JSString* str = text.mLatin1     ? JS_NewLatin1String(cx, std::move(text.mLatin1), text.mLength)
                  : text.mTwoByte ? JS_NewUCString(cx, std::move(text.mTwoByte), text.mLength)
                                  : JS_GetEmptyString(cx);
  if (!str) return false;
  args.rval().setString(str);
  return true;
}

// The names of a URL record's properties, in the order src/url.rs gives their values.
static const char* const kURLRecordNames[] = {"protocol", "username", "password", "host", "hostname", "port",
                                              "pathname", "search", "hash", "origin", "href"};

// __mrtURL(op, ...): the URL parser (src/url.rs), which prelude.js wraps as parseURL and withURLPart.
//   0, spec, base        `spec` parsed, against `base` unless that is undefined
//   1, href, part, value the URL `href` with a part (an index of the names above) set as URL's setter does
// Answers a plain object of the URL's parts, or null when a URL is not valid or the setter does nothing.
NATIVE(Global_mrtURL) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setNull();
  bool set = args.get(0).isInt32() && args[0].toInt32() == 1;
  std::string spec, other;
  if (!ArgUTF8(cx, args.get(1), spec)) return false;
  const char* s;
  size_t len;
  if (set) {
    if (!args.get(2).isInt32() || !ArgUTF8(cx, args.get(3), other)) return false;
    if (!mrt_url_set(spec.data(), spec.size(), args[2].toInt32(), other.data(), other.size(), &s, &len)) return true;
  } else {
    bool based = !args.get(2).isUndefined();
    if (based && !ArgUTF8(cx, args[2], other)) return false;
    if (!mrt_url_parse(spec.data(), spec.size(), based ? other.data() : nullptr, other.size(), &s, &len)) return true;
  }
  JS::RootedObject record(cx, JS_NewPlainObject(cx));
  if (!record) return false;
  JS::RootedValue value(cx);
  const char* end = s + len;
  for (const char* name : kURLRecordNames) {
    const char* stop = static_cast<const char*>(memchr(s, '\n', end - s));
    if (!stop) stop = end;
    if (!NewString(cx, s, stop - s, &value) || !JS_DefineProperty(cx, record, name, value, JSPROP_ENUMERATE)) return false;
    s = stop < end ? stop + 1 : end;
  }
  args.rval().setObject(*record);
  return true;
}

// __mrtDocumentURL(document, url, inherited, followsParent): the URL the document's <base href>
// resolves against, and the base URL it has without a <base> when that is another ("" for none), for the
// style of its background attributes; followsParent: `url` is the base URL of the parent's document, whose
// changes the host passes on
NATIVE(Global_mrtDocumentURL) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  std::string url, inherited;
  if (!ArgDOMString(cx, args.get(1), url) || !ArgDOMString(cx, args.get(2), inherited)) return false;
  if (uint32_t doc = NodeOf(args.get(0))) {
    mrt_dom_document_url(tJs->host, doc, url.data(), url.size(), inherited.data(), inherited.size(),
                         JS::ToBoolean(args.get(3)));
  }
  args.rval().setUndefined();
  return true;
}

NATIVE(Document_getElementById) {
  THIS_NODE;
  std::string id;
  if (!ArgDOMString(cx, args.get(0), id)) return false;
  return Wrap(cx, mrt_dom_get_element_by_id(tJs->host, self, id.data(), id.size()), args.rval());
}
// NS_NewHTMLElement from script: NewXULOrHTMLElement step 5.1, a defined name is constructed at
// once; if that throws, the exception is reported and the element is a plain one whose custom
// element state is failed
// A node just made by `doc`'s methods belongs to `doc` (nsINode::OwnerDoc); set before its reflector
// is made, whose global is its document's window.
static uint32_t OwnedBy(uint32_t doc, uint32_t id) {
  if (doc != 1 && id) mrt_dom_set_node_document(tJs->host, id, doc);
  return id;
}

static bool CreateHTMLElement(JSContext* cx, const std::string& tag, JS::MutableHandleValue rval, uint32_t doc = 1,
                              const std::string& is = std::string()) {
  // the name defined in the registry of `doc`'s window (none for a document without one)
  CustomElementDefinition* definition = LookupCustomElementDefinition(doc, tag, is);
  if (definition && definition->mLocalName == definition->mType) {
    if (DoCustomElementCreate(cx, definition, rval)) return true;
    ReportCustomElementException(cx, "constructor");
    uint32_t id = OwnedBy(doc, mrt_dom_create_element(tJs->host, tag.data(), tag.size()));
    mrt_dom_set_ce_state(tJs->host, id, CE_FAILED);
    return Wrap(cx, id, rval);
  }
  uint32_t id = OwnedBy(doc, mrt_dom_create_element(tJs->host, tag.data(), tag.size()));
  // An is value (createElement's `is` option) makes an undefined element of that type
  // (NewXULOrHTMLElement step 6.3); a customized built-in element of a defined type is upgraded at
  // once (step 4, synchronous custom elements), its constructor's exception reported.
  if (!is.empty() && !mrt_dom_is_custom_element_name(tag.data(), tag.size())) {
    tJs->ce.mIsValue[id] = is;
    mrt_dom_set_ce_state(tJs->host, id, CE_UNDEFINED);
    if (definition) {
      if (!Wrap(cx, id, rval)) return false;
      if (!Upgrade(cx, id, definition)) ReportCustomElementException(cx, "constructor");
      return true;
    }
  }
  return Wrap(cx, id, rval);
}
// nsContentUtils::IsValidElementLocalName and IsValidNamespacePrefix, over UTF-8 (bytes 0x80 and
// up stand for the non-ASCII characters both accept)
static bool IsHTMLWhitespaceByte(char c) { return c == ' ' || c == '\t' || c == '\n' || c == '\f' || c == '\r'; }
static bool IsAsciiAlphaByte(char c) { return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z'); }
static bool IsValidElementLocalName(const std::string& aName) {
  if (aName.empty()) return false;
  unsigned char first = aName[0];
  if (IsAsciiAlphaByte(first)) {
    for (size_t i = 1; i < aName.size(); i++) {
      char c = aName[i];
      if (c == 0 || IsHTMLWhitespaceByte(c) || c == '/' || c == '>') return false;
    }
    return true;
  }
  if (first == ':' || first == '_' || first >= 0x80) {
    for (size_t i = 1; i < aName.size(); i++) {
      unsigned char c = aName[i];
      if (!(IsAsciiAlphaByte(c) || (c >= '0' && c <= '9') || c == '-' || c == '.' || c == ':' || c == '_' || c >= 0x80)) return false;
    }
    return true;
  }
  return false;
}

static bool IsValidNamespacePrefix(const std::string& aPrefix) {
  for (char c : aPrefix) {
    if (c == 0 || IsHTMLWhitespaceByte(c) || c == '/' || c == '>') return false;
  }
  return true;
}

// The `is` member of createElement's (DOMString or ElementCreationOptions) options: a string is
// ignored, as is an object without `is` ("" then).
static bool ElementCreationIs(JSContext* cx, JS::HandleValue aOptions, std::string& aIs) {
  if (!aOptions.isObject()) return true;
  JS::RootedObject options(cx, &aOptions.toObject());
  JS::RootedValue is(cx);
  if (!JS_GetProperty(cx, options, "is", &is)) return false;
  return is.isUndefined() || ArgUTF8(cx, is, aIs);
}

NATIVE(Document_createElement) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  std::string tag;
  if (!ArgUTF8(cx, args.get(0), tag)) return false;
  // DOM #dom-document-createelement step 1
  if (!IsValidElementLocalName(tag)) return ThrowNamedDOMException(cx, "InvalidCharacterError", "String contains an invalid character");
  // steps 2 and 5: lowercased in an HTML document; in the HTML namespace in an HTML document or one
  // whose content type is application/xhtml+xml, else in no namespace
  if (IsHTMLDocument(self)) LowerASCII(tag);
  else if ((mrt_dom_node_flags(tJs->host, self) & DOC_CONTENT_TYPE) != CT_XHTML) {
    uint32_t id = mrt_dom_create_element_qualified(tJs->host, "", 0, "", SIZE_MAX, tag.data(), tag.size());
    return Wrap(cx, OwnedBy(self, id), args.rval());
  }
  std::string is;
  if (!ElementCreationIs(cx, args.get(1), is)) return false;
  return CreateHTMLElement(cx, tag, args.rval(), self, is);
}

// Document::CreateElementNS: the qualified name checked as nsContentUtils::GetNodeInfoFromQName
// (ParseQualifiedNameRelaxed, then IsValidNodeName), the case kept; the element keeps the namespace
// (null for an empty one) and the prefix. An HTML element goes through the custom element steps as
// createElement does, and gets its prefix after them (DOM #concept-create-element, step 6.1).
// The internal createElementNS steps (DOM #internal-createelementns-steps) for document `self`, its
// arguments converted here: Document.createElementNS and DOMImplementation.createDocument
// (native_nodes.h).
static bool CreateElementNS(JSContext* cx, uint32_t self, JS::HandleValue nsValue, JS::HandleValue qnameValue, JS::MutableHandleValue rval,
                            JS::HandleValue optionsValue = JS::UndefinedHandleValue) {
  AutoCEReaction ceReaction(cx);
  std::string nsURI, qname;
  if (!nsValue.isNullOrUndefined() && !ArgUTF8(cx, nsValue, nsURI)) return false;
  if (!ArgUTF8(cx, qnameValue, qname)) return false;
  std::string prefix, local = qname;
  bool hasPrefix = false;
  size_t colon = qname.find(':');
  if (colon != std::string::npos) {
    hasPrefix = true;
    prefix = qname.substr(0, colon);
    local = qname.substr(colon + 1);
    if (prefix.empty() || !IsValidNamespacePrefix(prefix) || local.empty() || !IsValidElementLocalName(local)) {
      return ThrowNamedDOMException(cx, "InvalidCharacterError", "String contains an invalid character");
    }
  } else if (!IsValidElementLocalName(qname)) {
    return ThrowNamedDOMException(cx, "InvalidCharacterError", "String contains an invalid character");
  }
  // IsValidNodeName
  const bool xmlns = nsURI == "http://www.w3.org/2000/xmlns/";
  bool valid = !hasPrefix ? ((local == "xmlns") == xmlns)
             : nsURI.empty() ? false
             : xmlns ? (prefix == "xmlns" && local != "xmlns")
             : prefix != "xmlns" && (nsURI == "http://www.w3.org/XML/1998/namespace" || prefix != "xml");
  if (!valid) {
    return ThrowNamedDOMException(cx, "NamespaceError", "An attempt was made to create or change an object in a way which is incorrect with regard to namespaces");
  }
  if (nsURI == "http://www.w3.org/1999/xhtml") {
    std::string is;
    if (!ElementCreationIs(cx, optionsValue, is)) return false;
    if (!CreateHTMLElement(cx, local, rval, self, is)) return false;
    if (hasPrefix) mrt_dom_set_element_prefix(tJs->host, NodeOf(rval), prefix.data(), prefix.size());
    return true;
  }
  uint32_t id = mrt_dom_create_element_qualified(tJs->host, nsURI.data(), nsURI.size(), prefix.data(), hasPrefix ? prefix.size() : SIZE_MAX,
                                                 local.data(), local.size());
  return Wrap(cx, OwnedBy(self, id), rval);
}
NATIVE(Document_createElementNS) {
  THIS_NODE;
  return CreateElementNS(cx, self, args.get(0), args.get(1), args.rval(), args.get(2));
}
NATIVE(Document_createTextNode) {
  THIS_NODE;
  std::string text;
  if (!ArgDOMString(cx, args.get(0), text)) return false;
  return Wrap(cx, OwnedBy(self, mrt_dom_create_text(tJs->host, text.data(), text.size())), args.rval());
}

NATIVE(Document_createComment) {
  THIS_NODE;
  std::string text;
  if (!ArgDOMString(cx, args.get(0), text)) return false;
  return Wrap(cx, OwnedBy(self, mrt_dom_create_node(tJs->host, 3, text.data(), text.size())), args.rval());
}
NATIVE(Document_createDocumentFragment) {
  THIS_NODE;
  return Wrap(cx, OwnedBy(self, mrt_dom_create_node(tJs->host, 5, nullptr, 0)), args.rval());
}

// The next code point of UTF-8 `s` at `i` (advanced past it); the bytes are valid UTF-8 (ArgUTF8).
static uint32_t NextCodePoint(const std::string& s, size_t& i) {
  unsigned char c = s[i++];
  if (c < 0x80) return c;
  int extra = c >= 0xf0 ? 3 : c >= 0xe0 ? 2 : 1;
  uint32_t cp = c & (0x3f >> extra);
  while (extra-- && i < s.size()) cp = (cp << 6) | (s[i++] & 0x3f);
  return cp;
}
// XML 1.0's Name production (#NT-Name), which a ProcessingInstruction's target must match.
static bool IsXMLName(const std::string& aName) {
  auto isStart = [](uint32_t c) {
    return c == ':' || (c >= 'A' && c <= 'Z') || c == '_' || (c >= 'a' && c <= 'z') || (c >= 0xC0 && c <= 0xD6) ||
           (c >= 0xD8 && c <= 0xF6) || (c >= 0xF8 && c <= 0x2FF) || (c >= 0x370 && c <= 0x37D) || (c >= 0x37F && c <= 0x1FFF) ||
           (c >= 0x200C && c <= 0x200D) || (c >= 0x2070 && c <= 0x218F) || (c >= 0x2C00 && c <= 0x2FEF) ||
           (c >= 0x3001 && c <= 0xD7FF) || (c >= 0xF900 && c <= 0xFDCF) || (c >= 0xFDF0 && c <= 0xFFFD) || (c >= 0x10000 && c <= 0xEFFFF);
  };
  auto isChar = [&](uint32_t c) {
    return isStart(c) || c == '-' || c == '.' || (c >= '0' && c <= '9') || c == 0xB7 || (c >= 0x300 && c <= 0x36F) ||
           (c >= 0x203F && c <= 0x2040);
  };
  if (aName.empty()) return false;
  size_t i = 0;
  if (!isStart(NextCodePoint(aName, i))) return false;
  while (i < aName.size()) {
    if (!isChar(NextCodePoint(aName, i))) return false;
  }
  return true;
}

// Document.createCDATASection(data) (DOM #dom-document-createcdatasection): not in an HTML document.
NATIVE(Document_createCDATASection) {
  THIS_NODE;
  if (!args.requireAtLeast(cx, "Document.createCDATASection", 1)) return false;
  std::string data;
  if (!ArgDOMString(cx, args.get(0), data)) return false;
  if (IsHTMLDocument(self)) return ThrowNamedDOMException(cx, "NotSupportedError", "Operation is not supported");
  if (data.find("]]>") != std::string::npos) {
    return ThrowNamedDOMException(cx, "InvalidCharacterError", "String contains an invalid character");
  }
  return Wrap(cx, OwnedBy(self, mrt_dom_create_node(tJs->host, 8, data.data(), data.size())), args.rval());
}

// Document.createProcessingInstruction(target, data) (DOM #dom-document-createprocessinginstruction).
NATIVE(Document_createProcessingInstruction) {
  THIS_NODE;
  if (!args.requireAtLeast(cx, "Document.createProcessingInstruction", 2)) return false;
  std::string target, data;
  if (!ArgUTF8(cx, args.get(0), target) || !ArgDOMString(cx, args.get(1), data)) return false;
  if (!IsXMLName(target) || data.find("?>") != std::string::npos) {
    return ThrowNamedDOMException(cx, "InvalidCharacterError", "String contains an invalid character");
  }
  return Wrap(cx, OwnedBy(self, mrt_dom_create_pi(tJs->host, target.data(), target.size(), data.data(), data.size())), args.rval());
}

static bool WrapWithProto(JSContext* cx, uint32_t id, JS::HandleObject proto, JS::MutableHandleValue rval);

// The document of the current global's window (the associated Document of a constructor's realm).
static uint32_t CurrentWindowDocument(JSContext* cx) {
  if (MrtJs::FrameWindow* w = FrameWindowOf(JS::CurrentGlobalOrNull(cx))) return w->doc;
  return 1;
}

// new Text(data), new Comment(data), new DocumentFragment(), new Document(): a node of the current
// global's document (a new XML document for Document, DOM #dom-document-document), with
// new.target's prototype when a subclass constructs it (GetDesiredProto).
static bool NodeConstructor(JSContext* cx, unsigned argc, JS::Value* vp, int aType, const char* aName) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!args.isConstructing()) return ThrowTypeError(cx, (std::string(aName) + " constructor: 'new' is required").c_str());
  std::string data;
  if ((aType == 3 || aType == 8) && !args.get(0).isUndefined() && !ArgDOMString(cx, args.get(0), data)) return false;
  JS::RootedObject newTarget(cx, &args.newTarget().toObject());
  JS::RootedValue protoVal(cx);
  if (!JS_GetProperty(cx, newTarget, "prototype", &protoVal)) return false;
  uint32_t doc = CurrentWindowDocument(cx);
  uint32_t id = aType == 3 ? mrt_dom_create_text(tJs->host, data.data(), data.size())
              : aType == 8 ? mrt_dom_create_node(tJs->host, 3, data.data(), data.size())
              : aType == 11 ? mrt_dom_create_node(tJs->host, 5, nullptr, 0)
                            : mrt_dom_create_document(tJs->host, DOC_XML | CT_XML | DOC_ABOUT_BLANK);
  if (aType != 9) OwnedBy(doc, id);
  int slot = ProtoSlotOf(id);
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  if (protoVal.isObject() && &protoVal.toObject() != &JS::GetReservedSlot(global, slot).toObject()) {
    JS::RootedObject proto(cx, &protoVal.toObject());
    return WrapWithProto(cx, id, proto, args.rval());
  }
  return Wrap(cx, id, args.rval());
}
static bool Text_constructor(JSContext* cx, unsigned argc, JS::Value* vp) { return NodeConstructor(cx, argc, vp, 3, "Text"); }
static bool Comment_constructor(JSContext* cx, unsigned argc, JS::Value* vp) { return NodeConstructor(cx, argc, vp, 8, "Comment"); }
static bool DocumentFragment_constructor(JSContext* cx, unsigned argc, JS::Value* vp) {
  return NodeConstructor(cx, argc, vp, 11, "DocumentFragment");
}
static bool Document_constructor(JSContext* cx, unsigned argc, JS::Value* vp) { return NodeConstructor(cx, argc, vp, 9, "Document"); }
// The is values createElement's option gave (there is no `is` attribute to copy) go to the copies,
// as Gecko's clone keeps CustomElementData's type: the original and its copy walked together, each
// copy left undefined for EnqueueUpgradesForNewSubtree (task 4881e). (Shadow trees are not walked.)
static void CopyIsValues(uint32_t aOriginal, uint32_t aCopy, bool aDeep) {
  auto& values = tJs->ce.mIsValue;
  if (values.empty()) return;
  for (uint32_t o = aOriginal, c = aCopy; o && c;
       o = aDeep ? NextInTree(o, aOriginal) : 0, c = aDeep ? NextInTree(c, aCopy) : 0) {
    auto it = values.find(o);
    if (it == values.end()) continue;
    std::string is = it->second;
    values[c] = std::move(is);
    if (mrt_dom_ce_state(tJs->host, c) == CE_UNCUSTOMIZED) mrt_dom_set_ce_state(tJs->host, c, CE_UNDEFINED);
  }
}

// The copy of node `aNode` (mrt_dom_clone), made for document `aDocument` if that is not 0, with the
// values of its inputs and textareas (HTML's cloning steps).
//
// The arena copies all of their state but a dirty value itself. __mrt.controlValue (bridge.js) has it,
// in a table of the window whose `value` accessor the element has: the original's and the copy's can be
// two windows. The copy's document is set first, since its reflector is made here.
static uint32_t CloneWithValues(JSContext* cx, uint32_t aNode, bool aDeep, uint32_t aDocument) {
  size_t count = 0;
  uint32_t clone = mrt_dom_clone(tJs->host, aNode, aDeep, &count);
  if (aDocument) mrt_dom_place_in(tJs->host, clone, aDocument);
  // (the ids first, as in Query)
  std::vector<uint32_t> ids(count * 2);
  for (size_t i = 0; i < ids.size(); i++) ids[i] = mrt_dom_result(tJs->host, i);
  JS::RootedValueArray<2> args(cx);
  JS::RootedValue value(cx), ignored(cx);
  // an element's value read (`args[1]` undefined) or set, in its own window
  auto controlValue = [&](uint32_t aControl, JS::MutableHandleValue aRval) {
    if (!Wrap(cx, aControl, args[0])) return false;
    JSAutoRealm realm(cx, &args[0].toObject());
    return JS_WrapValue(cx, args[1]) && CallMrtHook(cx, "controlValue", args, aRval);
  };
  for (size_t i = 0; i < count; i++) {
    args[1].setUndefined();
    if (controlValue(ids[2 * i], &value) && !value.isUndefined()) {
      args[1].set(value);
      if (controlValue(ids[2 * i + 1], &ignored)) continue;
    }
    JS_ClearPendingException(cx);
  }
  return clone;
}

NATIVE(Node_cloneNode) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  if (mrt_dom_kind(tJs->host, self) == KIND_SHADOW_ROOT) {
    ThrowNamedDOMException(cx, "NotSupportedError", "ShadowRoot nodes are not clonable.");
    return false;
  }
  uint32_t clone = CloneWithValues(cx, self, JS::ToBoolean(args.get(0)));
  CopyIsValues(self, clone, JS::ToBoolean(args.get(0)));
  EnqueueUpgradesForNewSubtree(clone);
  return Wrap(cx, clone, args.rval());
}
// document.importNode(node, deep): a copy for this document. All documents share one arena here,
// so it is cloneNode's copy, with upgrade reactions for its defined custom elements (Gecko clones it
// with synchronous custom elements off). A document or a shadow root cannot be imported (DOM
// #dom-document-importnode step 1; Gecko's ShadowRoot::Clone refuses).
NATIVE(Document_importNode) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  AutoCEReaction ceReaction(cx);
  // an Attr: a detached copy in this document (bridge.js's Attr, through its adapter)
  bool isAttr;
  if (!IsAttrValue(cx, args.get(0), &isAttr)) return false;
  if (isAttr) {
    JS::RootedValueArray<2> a(cx);
    a[0].set(args.thisv());
    a[1].set(args.get(0));
    return CallAttrAdapter(cx, "attrImport", a, args.rval());
  }
  uint32_t node;
  if (!ArgNode(cx, args, 0, &node)) return false;
  int kind = mrt_dom_kind(tJs->host, node);
  if (kind == KIND_DOCUMENT || kind == KIND_SHADOW_ROOT) {
    ThrowNamedDOMException(cx, "NotSupportedError", "Operation is not supported");
    return false;
  }
  // the copy belongs to the importing document, its templates' contents to that document's contents
  // owner (Document::ImportNode, nsINode::CloneAndAdopt)
  uint32_t clone = CloneWithValues(cx, node, JS::ToBoolean(args.get(1)), NodeOf(args.thisv()));
  CopyIsValues(node, clone, JS::ToBoolean(args.get(1)));
  EnqueueUpgradesForNewSubtree(clone);
  return Wrap(cx, clone, args.rval());
}

// document.adoptNode(node): the node taken out of its parent (Gecko's AdoptNode; the owner document
// does not change, one arena). A document cannot be adopted, a shadow root throws, and a template's
// contents (a fragment with a host) is returned as it is (DOM #dom-document-adoptnode step 3).
NATIVE(Document_adoptNode) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  AutoCEReaction ceReaction(cx);
  // an Attr: taken from its element (DOM #concept-node-adopt step 2) into this document, through
  // bridge.js's Attr adapter
  bool isAttr;
  if (!IsAttrValue(cx, args.get(0), &isAttr)) return false;
  if (isAttr) {
    JS::RootedValueArray<2> a(cx);
    a[0].set(args.thisv());
    a[1].set(args.get(0));
    return CallAttrAdapter(cx, "attrAdopt", a, args.rval());
  }
  uint32_t node;
  if (!ArgNode(cx, args, 0, &node)) return false;
  if (mrt_dom_kind(tJs->host, node) == KIND_DOCUMENT) {
    ThrowNamedDOMException(cx, "NotSupportedError", "Operation is not supported");
    return false;
  }
  if (mrt_dom_kind(tJs->host, node) == KIND_SHADOW_ROOT) {
    return ThrowNamedDOMException(cx, "HierarchyRequestError", "Node cannot be inserted at the specified point in the hierarchy");
  }
  if (mrt_dom_kind(tJs->host, node) == KIND_FRAGMENT && mrt_dom_fragment_host(tJs->host, node)) {
    args.rval().set(args.get(0));
    return true;
  }
  if (uint32_t parent = ParentNode(node)) RemoveChildInternal(cx, parent, node);
  if (uint32_t doc = NodeOf(args.thisv())) mrt_dom_adopt(tJs->host, node, doc);
  args.rval().set(args.get(0));
  return true;
}

NATIVE(Element_getAttributeNames) {
  THIS_NODE;
  const char* s;
  size_t len;
  mrt_dom_attr_names(tJs->host, self, &s, &len);
  JS::RootedObject arr(cx, JS::NewArrayObject(cx, 0));
  if (!arr) return false;
  uint32_t n = 0;
  size_t start = 0;
  for (size_t i = 0; i <= len; i++) {
    if (i == len || s[i] == '\n') {
      if (i > start) {
        JS::RootedValue v(cx);
        if (!NewString(cx, s + start, i - start, &v) || !JS_SetElement(cx, arr, n++, v)) return false;
      }
      start = i + 1;
    }
  }
  args.rval().setObject(*arr);
  return true;
}
// __mrtParseFragment(html): a new DocumentFragment holding the parsed markup (glue/bridge.js uses it
// for innerHTML, outerHTML and insertAdjacentHTML).
// __mrtParseFragment(html, context): a new fragment of `html` parsed in the context of element
// `context` (nsContentUtils::ParseFragmentHTML), or of a <body> when it is not given.
NATIVE(Global_mrtParseFragment) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  std::string html;
  if (!ArgDOMString(cx, args.get(0), html)) return false;
  uint32_t context = 0;
  if (args.get(1).isObject() && !ArgNode(cx, args, 1, &context)) return false;
  uint32_t fragment = mrt_dom_parse_fragment(tJs->host, html.data(), html.size(), context, 0);
  EnqueueUpgradesForNewSubtree(fragment);
  return Wrap(cx, fragment, args.rval());
}

// ---- HTMLTemplateElement ----

NATIVE(HTMLTemplateElement_content) {
  THIS_NODE;
  return Wrap(cx, mrt_dom_template_contents(tJs->host, self), args.rval());
}
static const JSPropertySpec kHTMLTemplateElementProps[] = {
    JS_PSG("content", HTMLTemplateElement_content, JSPROP_ENUMERATE), JS_PS_END};

// ---- shadow DOM: the tree side (dom/base/Element.cpp, ShadowRoot.cpp, HTMLSlotElement.cpp) ----

static CustomElementDefinition* LookupCustomElementDefinitionFor(uint32_t aElement);
static CustomElementDefinition* GetCustomElementDefinition(uint32_t aElement);

// Element::AttachShadow: `init.mode` is required ("open" or "closed", a TypeError otherwise, as the
// WebIDL enum conversion throws); NotSupportedError for an element that cannot host one
// (CanAttachShadowDOM, including a custom element definition's disabledFeatures: ["shadow"]) or
// that already has one that is not declarative of the same mode.
NATIVE(Element_attachShadow) {
  THIS_NODE;
  if (!args.get(0).isObject()) {
    ThrowTypeError(cx, "Element.attachShadow: Argument 1 is not an object.");
    return false;
  }
  JS::RootedObject init(cx, &args[0].toObject());
  JS::RootedValue v(cx);
  std::string mode, slotAssignment;
  if (!JS_GetProperty(cx, init, "mode", &v)) return false;
  if (v.isUndefined()) {
    ThrowTypeError(cx, "Element.attachShadow: Missing required 'mode' member of ShadowRootInit.");
    return false;
  }
  if (!ArgUTF8(cx, v, mode)) return false;
  uint32_t flags;
  if (mode == "open") {
    flags = 0;
  } else if (mode == "closed") {
    flags = SR_CLOSED;
  } else {
    ThrowTypeError(cx, "Element.attachShadow: '%s' (value of 'mode' member of ShadowRootInit) is not a valid value for enumeration ShadowRootMode.", mode.c_str());
    return false;
  }
  static const std::pair<const char*, uint32_t> kBools[] = {
      {"clonable", SR_CLONABLE}, {"serializable", SR_SERIALIZABLE}, {"delegatesFocus", SR_DELEGATES_FOCUS}};
  for (auto& [name, bit] : kBools) {
    if (!JS_GetProperty(cx, init, name, &v)) return false;
    if (JS::ToBoolean(v)) flags |= bit;
  }
  if (!JS_GetProperty(cx, init, "slotAssignment", &v)) return false;
  if (!v.isUndefined()) {
    if (!ArgUTF8(cx, v, slotAssignment)) return false;
    if (slotAssignment == "manual") {
      flags |= SR_MANUAL_SLOTS;
    } else if (slotAssignment != "named") {
      ThrowTypeError(cx, "Element.attachShadow: '%s' (value of 'slotAssignment' member of ShadowRootInit) is not a valid value for enumeration SlotAssignmentMode.", slotAssignment.c_str());
      return false;
    }
  }
  // CanAttachShadowDOM step 3: the definition, or the one the name would get if not yet upgraded
  if (mrt_dom_kind(tJs->host, self) == KIND_ELEMENT && mrt_dom_ce_state(tJs->host, self) != CE_UNCUSTOMIZED) {
    CustomElementDefinition* definition = GetCustomElementDefinition(self);
    if (!definition) definition = LookupCustomElementDefinitionFor(self);
    if (definition && definition->mDisableShadow) {
      ThrowNamedDOMException(cx, "NotSupportedError", "Unable to attach ShadowDOM");
      return false;
    }
  }
  int32_t ceState = mrt_dom_ce_state(tJs->host, self);
  if (ceState == CE_PRECUSTOMIZED || ceState == CE_CUSTOM) flags |= SR_FOR_INTERNALS;
  bool hadRoot = mrt_dom_link(tJs->host, self, LINK_SHADOW_ROOT) != 0;
  int64_t root = mrt_dom_attach_shadow(tJs->host, self, flags);
  if (root < 0) {
    ThrowNamedDOMException(cx, "NotSupportedError", "%s", hadRoot ? "Unable to re-attach to existing ShadowDOM" : "Unable to attach ShadowDOM");
    return false;
  }
  return Wrap(cx, uint32_t(root), args.rval());
}

// shadowRoot: an open shadow root, null for a closed one (Element::GetShadowRootByMode).
NATIVE(Element_shadowRoot) {
  THIS_NODE;
  uint32_t root = mrt_dom_link(tJs->host, self, LINK_SHADOW_ROOT);
  if (root && (mrt_dom_shadow_flags(tJs->host, root) & SR_CLOSED)) root = 0;
  return Wrap(cx, root, args.rval());
}

// assignedSlot (Slottable, on Element and Text): the slot, null when it is in a closed shadow root
// (nsIContent::GetAssignedSlotByMode).
NATIVE(Slottable_assignedSlot) {
  THIS_NODE;
  uint32_t slot = mrt_dom_link(tJs->host, self, LINK_ASSIGNED_SLOT);
  if (slot && (mrt_dom_shadow_flags(tJs->host, ContainingShadow(slot)) & SR_CLOSED)) slot = 0;
  return Wrap(cx, slot, args.rval());
}

static bool ShadowFlag(JSContext* cx, unsigned argc, JS::Value* vp, uint32_t aFlag) {
  THIS_NODE;
  int32_t flags = mrt_dom_shadow_flags(tJs->host, self);
  if (flags < 0) {
    ThrowTypeError(cx, "'this' is not a ShadowRoot");
    return false;
  }
  args.rval().setBoolean(flags & aFlag);
  return true;
}
NATIVE(ShadowRoot_host) {
  THIS_NODE;
  return Wrap(cx, mrt_dom_link(tJs->host, self, LINK_HOST), args.rval());
}
NATIVE(ShadowRoot_mode) {
  THIS_NODE;
  bool closed = mrt_dom_shadow_flags(tJs->host, self) & SR_CLOSED;
  return NewString(cx, closed ? "closed" : "open", closed ? 6 : 4, args.rval());
}
NATIVE(ShadowRoot_slotAssignment) {
  THIS_NODE;
  bool manual = mrt_dom_shadow_flags(tJs->host, self) & SR_MANUAL_SLOTS;
  return NewString(cx, manual ? "manual" : "named", manual ? 6 : 5, args.rval());
}
NATIVE(ShadowRoot_clonable) { return ShadowFlag(cx, argc, vp, SR_CLONABLE); }
NATIVE(ShadowRoot_serializable) { return ShadowFlag(cx, argc, vp, SR_SERIALIZABLE); }
NATIVE(ShadowRoot_delegatesFocus) { return ShadowFlag(cx, argc, vp, SR_DELEGATES_FOCUS); }
// (bridge.js, which has the focus, puts its own getter in this one's place)
NATIVE(ShadowRoot_activeElement) {
  THIS_NODE;
  args.rval().setNull();
  return true;
}
static const JSPropertySpec kShadowRootProps[] = {
    JS_PSG("host", ShadowRoot_host, JSPROP_ENUMERATE),
    JS_PSG("mode", ShadowRoot_mode, JSPROP_ENUMERATE),
    JS_PSG("delegatesFocus", ShadowRoot_delegatesFocus, JSPROP_ENUMERATE),
    JS_PSG("slotAssignment", ShadowRoot_slotAssignment, JSPROP_ENUMERATE),
    JS_PSG("clonable", ShadowRoot_clonable, JSPROP_ENUMERATE),
    JS_PSG("serializable", ShadowRoot_serializable, JSPROP_ENUMERATE),
    JS_PSG("activeElement", ShadowRoot_activeElement, JSPROP_ENUMERATE),
    JS_PS_END};
static bool Document_getElementById(JSContext* cx, unsigned argc, JS::Value* vp);
static const JSFunctionSpec kShadowRootFns[] = {
    JS_FN("getElementById", Document_getElementById, 1, JSPROP_ENUMERATE), JS_FS_END};

// HTMLSlotElement.assignedNodes and assignedElements, with `flatten` (HTMLSlotElement::AssignedNodes:
// flattened, a slot in the list is replaced by its own flattened assigned nodes, and a slot with
// none gives its children, flattened the same way).
static void FlattenAssignedNodes(uint32_t aSlot, std::vector<uint32_t>& aOut, bool aFlatten, bool aTop) {
  std::vector<uint32_t> nodes;
  int32_t n = mrt_dom_assigned_nodes(tJs->host, aSlot);
  for (int32_t i = 0; i < n; i++) nodes.push_back(mrt_dom_result(tJs->host, i));
  if (aFlatten && nodes.empty() && (!aTop || ContainingShadow(aSlot))) {
    // a slot with no assigned nodes stands for its children (fallback content)
    for (uint32_t c = mrt_dom_link(tJs->host, aSlot, LINK_FIRST); c; c = mrt_dom_link(tJs->host, c, LINK_NEXT)) {
      int kind = mrt_dom_kind(tJs->host, c);
      if (kind == KIND_ELEMENT || kind == KIND_TEXT) nodes.push_back(c);
    }
  }
  for (uint32_t node : nodes) {
    if (aFlatten && IsSlot(node) && ContainingShadow(node)) {
      FlattenAssignedNodes(node, aOut, true, false);
    } else {
      aOut.push_back(node);
    }
  }
}
static bool AssignedNodes(JSContext* cx, unsigned argc, JS::Value* vp, bool aElementsOnly) {
  THIS_NODE;
  bool flatten = false;
  if (args.get(0).isObject()) {
    JS::RootedObject opts(cx, &args[0].toObject());
    JS::RootedValue v(cx);
    if (!JS_GetProperty(cx, opts, "flatten", &v)) return false;
    flatten = JS::ToBoolean(v);
  }
  std::vector<uint32_t> nodes;
  if (IsSlot(self)) FlattenAssignedNodes(self, nodes, flatten, true);
  JS::RootedObject arr(cx, JS::NewArrayObject(cx, 0));
  if (!arr) return false;
  JS::RootedValue item(cx);
  uint32_t i = 0;
  for (uint32_t node : nodes) {
    if (aElementsOnly && mrt_dom_kind(tJs->host, node) != KIND_ELEMENT) continue;
    if (!Wrap(cx, node, &item) || !JS_SetElement(cx, arr, i++, item)) return false;
  }
  args.rval().setObject(*arr);
  return true;
}
NATIVE(HTMLSlotElement_assignedNodes) { return AssignedNodes(cx, argc, vp, false); }
NATIVE(HTMLSlotElement_assignedElements) { return AssignedNodes(cx, argc, vp, true); }
// HTMLSlotElement.assign(...nodes), each an Element or a Text (HTMLSlotElement::Assign, in
// mrt_dom_slot_assign): the slots whose assignment changed get their slotchange, in Gecko's order.
NATIVE(HTMLSlotElement_assign) {
  THIS_NODE;
  std::vector<uint32_t> nodes;
  for (unsigned i = 0; i < args.length(); i++) {
    uint32_t node = NodeOf(args[i]);
    int kind = node ? mrt_dom_kind(tJs->host, node) : -1;
    if (kind != KIND_ELEMENT && kind != KIND_TEXT) {
      ThrowTypeError(cx, "HTMLSlotElement.assign: Argument %u could not be converted to any of: Element, Text.", i + 1);
      return false;
    }
    nodes.push_back(node);
  }
  int32_t n = mrt_dom_slot_assign(tJs->host, self, nodes.data(), nodes.size());
  std::vector<uint32_t> changed;
  for (int32_t i = 0; i < n; i++) changed.push_back(mrt_dom_result(tJs->host, i));
  for (uint32_t slot : changed) SignalSlotChange(cx, slot);
  args.rval().setUndefined();
  return true;
}
static const JSFunctionSpec kHTMLSlotElementFns[] = {
    JS_FN("assignedNodes", HTMLSlotElement_assignedNodes, 0, JSPROP_ENUMERATE),
    JS_FN("assignedElements", HTMLSlotElement_assignedElements, 0, JSPROP_ENUMERATE),
    JS_FN("assign", HTMLSlotElement_assign, 0, JSPROP_ENUMERATE),
    JS_FS_END};

// ---- custom elements: the constructor and the registry ----

// The reflector of a new or upgraded custom element with the prototype its constructor asked for
// (GetOrCreateDOMReflector with a given prototype). Preserved, as Gecko preserves a reflector whose
// prototype is not its interface's, so the prototype and the constructor's fields survive GC.
static bool WrapWithProto(JSContext* cx, uint32_t id, JS::HandleObject proto, JS::MutableHandleValue rval) {
  MrtJs* js = tJs;
  if (!(id < js->cache.size() && js->cache[id])) {
    JS::RootedObject obj(cx, NewReflector(cx, id, ProtoSlotOf(id), proto));
    if (!obj) return false;
    if (id >= js->cache.size()) {
      size_t n = std::max<size_t>(id + 1, js->cache.size() * 2);
      js->cache.resize(n);
      js->preserved.resize(n);
    }
    js->cache[id] = obj;
  }
  js->preserved[id] = 1;
  rval.setObject(*js->cache[id].get());
  return true;
}

// HTMLConstructor (dom/bindings/BindingUtils.cpp): `HTMLElement`, or the interface of the tag a
// customized built-in element extends (`HTMLButtonElement`), called as `super()` from a custom
// element's constructor.
static bool HTMLConstructor(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!args.isConstructing()) {
    ThrowTypeError(cx, "HTMLElement constructor: 'new' is required");
    return false;
  }
  CustomElements& ce = tJs->ce;
  JS::RootedObject newTarget(cx, &args.newTarget().toObject());
  // 1. NewTarget is HTMLElement itself.
  if (newTarget == &args.callee()) {
    ThrowTypeError(cx, "Illegal constructor.");
    return false;
  }
  // 4-5. The definition whose constructor is NewTarget, in the current global's registry.
  CustomElementDefinition* definition = LookupCustomElementDefinition(CurrentRegistry(cx), newTarget);
  if (!definition) {
    ThrowTypeError(cx, "Illegal constructor.");
    return false;
  }
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  // 6-7. The active function is HTMLElement for an autonomous custom element, else the interface of
  // the tag it extends: their prototypes (an interface object's `prototype` is read-only and
  // permanent) are the same.
  {
    // (define() took only a tag of kHTMLTags: one is found)
    int slot = SLOT_HTML_ELEMENT;
    if (definition->mLocalName != definition->mType) {
      for (const auto& t : kHTMLTags) {
        if (definition->mLocalName == t.tag && t.interface >= 0) slot = SLOT_HTML_INTERFACES + t.interface;
      }
      if (slot != SLOT_HTML_ELEMENT && !EnsureHTMLInterface(cx, global, slot - SLOT_HTML_INTERFACES)) return false;
    }
    JS::RootedObject callee(cx, &args.callee());
    JS::RootedValue calleeProto(cx);
    if (!JS_GetProperty(cx, callee, "prototype", &calleeProto)) return false;
    if (!calleeProto.isObject() || &calleeProto.toObject() != &JS::GetReservedSlot(global, slot).toObject()) {
      ThrowTypeError(cx, "Illegal constructor.");
      return false;
    }
  }
  // 10-11. GetDesiredProto: NewTarget.prototype, or HTMLElement.prototype if it is not an object.
  JS::RootedValue protoVal(cx);
  if (!JS_GetProperty(cx, newTarget, "prototype", &protoVal)) return false;
  JS::RootedObject desiredProto(cx, protoVal.isObject() ? &protoVal.toObject()
                                                        : &JS::GetReservedSlot(global, SLOT_HTML_ELEMENT).toObject());
  uint32_t element;
  if (definition->mConstructionStack.empty()) {
    // 9. Direct construction (`new X()`, or createElement of a defined name): a new element of
    // the current global's document, custom, with this definition.
    element = OwnedBy(DocOfWindowGlobal(global), mrt_dom_create_element(tJs->host, definition->mLocalName.data(), definition->mLocalName.size()));
    mrt_dom_set_ce_state(tJs->host, element, CE_CUSTOM);
    ce.mElementDefinition[element] = definition;
    BecomeCustomControl(element, definition);
    // a customized built-in element's is value is its type
    if (definition->mLocalName != definition->mType) ce.mIsValue[element] = definition->mType;
  } else {
    // 12-15. An upgrade: the element being upgraded takes the constructor's prototype.
    element = definition->mConstructionStack.back();
    if (element == ALREADY_CONSTRUCTED_MARKER) {
      ThrowTypeError(cx, "Cannot instantiate a custom element inside its own constructor during upgrades");
      return false;
    }
    if (element < tJs->cache.size() && tJs->cache[element]) {
      JS::RootedObject reflector(cx, tJs->cache[element].get());
      if (!JS_SetPrototype(cx, reflector, desiredProto)) return false;
    }
    definition->mConstructionStack.back() = ALREADY_CONSTRUCTED_MARKER;
  }
  // 16.
  return WrapWithProto(cx, element, desiredProto, args.rval());
}

// DoCustomElementCreate (nsContentUtils.cpp): createElement of a defined name runs its constructor
// at once and checks what it made.
static bool DoCustomElementCreate(JSContext* cx, CustomElementDefinition* aDefinition, JS::MutableHandleValue rval) {
  JS::RootedValue constructor(cx, JS::ObjectValue(*aDefinition->mConstructor.get()));
  JS::RootedObject result(cx);
  if (!JS::Construct(cx, constructor, JS::HandleValueArray::empty(), &result)) return false;
  rval.setObject(*result);
  uint32_t element = NodeOf(rval);
  const char* name;
  size_t len;
  if (!element || mrt_dom_kind(tJs->host, element) != KIND_ELEMENT || mrt_dom_name(tJs->host, element, &name, &len) != NS_HTML) {
    ThrowTypeError(cx, "\"this\" doesn't implement interface HTMLElement.");
    return false;
  }
  const char* attrs;
  size_t attrs_len;
  mrt_dom_attr_names(tJs->host, element, &attrs, &attrs_len);
  if (mrt_dom_link(tJs->host, element, 0) || mrt_dom_link(tJs->host, element, 1) || attrs_len ||
      LocalName(element) != aDefinition->mLocalName) {
    ThrowNamedDOMException(cx, "NotSupportedError", "Operation is not supported");
    return false;
  }
  return true;
}

// The CustomElementRegistry methods use the registry of `this`'s window (THIS_REGISTRY).

// The string sequence in property `aProp` of the constructor (JSObjectToAtomArray), for
// observedAttributes and disabledFeatures.
static bool JSObjectToStringArray(JSContext* cx, JS::HandleObject aConstructor, const char* aProp,
                                  std::vector<std::string>& aArray) {
  JS::RootedValue iterable(cx);
  if (!JS_GetProperty(cx, aConstructor, aProp, &iterable)) return false;
  if (iterable.isUndefined()) return true;
  JS::ForOfIterator iter(cx);
  if (!iter.init(iterable, JS::ForOfIterator::AllowNonIterable)) return false;
  if (!iter.valueIsIterable()) {
    ThrowTypeError(cx, "CustomElementRegistry.define: %s can't be converted to a sequence.", aProp);
    return false;
  }
  JS::RootedValue v(cx);
  while (true) {
    bool done;
    if (!iter.next(&v, &done)) return false;
    if (done) break;
    std::string s;
    if (!ArgUTF8(cx, v, s)) return false;
    aArray.push_back(std::move(s));
  }
  return true;
}

// One lifecycle callback from the prototype: null if undefined, else it must be callable.
static bool GetLifecycleCallback(JSContext* cx, JS::HandleObject aPrototype, const char* aName,
                                 JS::Heap<JSObject*>* aOut) {
  JS::RootedValue v(cx);
  if (!JS_GetProperty(cx, aPrototype, aName, &v)) return false;
  if (v.isUndefined()) return true;
  if (!v.isObject() || !JS::IsCallable(&v.toObject())) {
    ThrowTypeError(cx, "CustomElementRegistry.define: '%s' is not a function.", aName);
    return false;
  }
  if (aOut) *aOut = &v.toObject();
  return true;
}

// CustomElementRegistry::Define (https://html.spec.whatwg.org/#dom-customelementregistry-define).
// window.customElements, an object of its own class so that the registry's members can check `this`
static const JSClass kCustomElementRegistryClass = {"CustomElementRegistry", 0};
static bool IsCustomElementRegistry(JS::HandleValue v) {
  if (!v.isObject()) return false;
  JSObject* obj = &v.toObject();
  if (js::IsCrossCompartmentWrapper(obj) && !(obj = js::CheckedUnwrapStatic(obj))) return false;
  return JS::GetClass(obj) == &kCustomElementRegistryClass;
}
// The registry data of window.customElements object `v` (checked by IsCustomElementRegistry): that
// of the window it was made for, whose global it is in.
static CustomElementRegistryData* RegistryOf(JS::HandleValue v) {
  JSObject* obj = js::UncheckedUnwrap(&v.toObject());
  return RegistryForDoc(DocOfWindowGlobal(JS::GetNonCCWObjectGlobal(obj)));
}
#define THIS_REGISTRY \
  if (!IsCustomElementRegistry(args.thisv())) return ThrowNotImplementing(cx, args)

NATIVE(CustomElementRegistry_define) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  THIS_REGISTRY;
  AutoCEReaction ceReaction(cx);
  CustomElementRegistryData* registry = RegistryOf(args.thisv());
  if (!registry) {
    // the registry of a window that is gone from this runtime
    ThrowNamedDOMException(cx, "NotSupportedError", "Operation is not supported");
    return false;
  }
  CustomElementRegistryData& ce = *registry;
  std::string name;
  if (!ArgUTF8(cx, args.get(0), name)) return false;
  // 1.
  if (!args.get(1).isObject() || !JS::IsConstructor(&args.get(1).toObject())) {
    ThrowTypeError(cx, "CustomElementRegistry.define: Argument 2 is not a constructor.");
    return false;
  }
  JS::RootedObject constructor(cx, &args.get(1).toObject());
  // 2-4.
  if (!mrt_dom_is_custom_element_name(name.data(), name.size())) {
    ThrowNamedDOMException(cx, "SyntaxError", "'%s' is not a valid custom element name", name.c_str());
    return false;
  }
  if (ce.mCustomDefinitions.count(name)) {
    ThrowNamedDOMException(cx, "NotSupportedError", "'%s' has already been defined as a custom element", name.c_str());
    return false;
  }
  if (CustomElementDefinition* other = LookupCustomElementDefinition(registry, constructor)) {
    ThrowNamedDOMException(cx, "NotSupportedError", "'%s' and '%s' have the same constructor", name.c_str(), other->mType.c_str());
    return false;
  }
  // 5-7. `extends`: a customized built-in element, whose local name is the tag it extends (task
  // 4881e, B276). The tag must be HTML's, with an interface of its own or HTMLElement (not
  // HTMLUnknownElement, nor bgsound or multicol, which Gecko's tag list has with that interface).
  std::string localName = name;
  if (args.get(2).isObject()) {
    JS::RootedObject options(cx, &args.get(2).toObject());
    JS::RootedValue extends(cx);
    if (!JS_GetProperty(cx, options, "extends", &extends)) return false;
    if (!extends.isUndefined()) {
      std::string tag;
      if (!ArgUTF8(cx, extends, tag)) return false;
      if (mrt_dom_is_custom_element_name(tag.data(), tag.size())) {
        ThrowNamedDOMException(cx, "NotSupportedError", "'%s' cannot extend a custom element", name.c_str());
        return false;
      }
      bool known = false;
      for (const auto& t : kHTMLTags) known = known || (tag == t.tag && tag != "bgsound" && tag != "multicol");
      if (!known) {
        ThrowNamedDOMException(cx, "NotSupportedError", "Operation is not supported");
        return false;
      }
      localName = tag;
    }
  }
  // 8.
  if (ce.mIsCustomDefinitionRunning) {
    ThrowNamedDOMException(cx, "NotSupportedError", "Cannot define a custom element while defining another custom element");
    return false;
  }
  auto definition = std::make_unique<CustomElementDefinition>();
  definition->mType = name;
  definition->mLocalName = localName;
  {
    // 9-14, with the "running" flag set (AutoRestore).
    struct Restore {
      bool& flag;
      ~Restore() { flag = false; }
    } restore{ce.mIsCustomDefinitionRunning};
    ce.mIsCustomDefinitionRunning = true;
    JS::RootedValue prototype(cx);
    if (!JS_GetProperty(cx, constructor, "prototype", &prototype)) return false;
    if (!prototype.isObject()) {
      ThrowTypeError(cx, "CustomElementRegistry.define: constructor.prototype is not an object.");
      return false;
    }
    JS::RootedObject proto(cx, &prototype.toObject());
    // the LifecycleCallbacks dictionary's members, read in its (alphabetical) order
    if (!GetLifecycleCallback(cx, proto, "adoptedCallback", &definition->mAdoptedCallback) ||
        !GetLifecycleCallback(cx, proto, "attributeChangedCallback", &definition->mAttributeChangedCallback) ||
        !GetLifecycleCallback(cx, proto, "connectedCallback", &definition->mConnectedCallback) ||
        !GetLifecycleCallback(cx, proto, "connectedMoveCallback", &definition->mConnectedMoveCallback) ||
        !GetLifecycleCallback(cx, proto, "disconnectedCallback", &definition->mDisconnectedCallback)) {
      return false;
    }
    if (definition->mAttributeChangedCallback &&
        !JSObjectToStringArray(cx, constructor, "observedAttributes", definition->mObservedAttributes)) {
      return false;
    }
    std::vector<std::string> disabledFeatures;
    if (!JSObjectToStringArray(cx, constructor, "disabledFeatures", disabledFeatures)) return false;
    for (const std::string& f : disabledFeatures) {
      if (f == "internals") definition->mDisableInternals = true;
      if (f == "shadow") definition->mDisableShadow = true;
    }
    JS::RootedValue formAssociated(cx);
    if (!JS_GetProperty(cx, constructor, "formAssociated", &formAssociated)) return false;
    definition->mFormAssociated = JS::ToBoolean(formAssociated);
    if (definition->mFormAssociated) {
      if (!GetLifecycleCallback(cx, proto, "formAssociatedCallback", &definition->mFormAssociatedCallback) ||
          !GetLifecycleCallback(cx, proto, "formDisabledCallback", &definition->mFormDisabledCallback) ||
          !GetLifecycleCallback(cx, proto, "formResetCallback", &definition->mFormResetCallback) ||
          !GetLifecycleCallback(cx, proto, "formStateRestoreCallback", &definition->mFormStateRestoreCallback)) {
        return false;
      }
    }
  }
  // 15-16.
  definition->mConstructor = constructor;
  CustomElementDefinition* def = definition.get();
  ce.mDefinitions.push_back(std::move(definition));
  ce.mCustomDefinitions[name] = def;
  tJs->ce.mDefinitionCount++;
  // 18. UpgradeCandidates: the connected undefined elements of that type in its window's document,
  // in tree order.
  for (uint32_t n = ce.mDoc; n; n = NextInSubtree(n, ce.mDoc)) {
    if (mrt_dom_ce_state(tJs->host, n) == CE_UNDEFINED && LookupCustomElementDefinitionFor(n) == def) EnqueueUpgradeReaction(n, def);
  }
  // 19. whenDefined's promise.
  auto it = ce.mWhenDefinedPromiseMap.find(name);
  if (it != ce.mWhenDefinedPromiseMap.end()) {
    JS::RootedObject promise(cx, it->second.get());
    ce.mWhenDefinedPromiseMap.erase(it);
    // (the promise is of the realm that asked, maybe another compartment's)
    JS::RootedValue ctor(cx, JS::ObjectValue(*constructor));
    if (!JS_WrapObject(cx, &promise) || !JS::ResolvePromise(cx, promise, ctor)) return false;
  }
  args.rval().setUndefined();
  return true;
}

NATIVE(CustomElementRegistry_get) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  THIS_REGISTRY;
  std::string name;
  if (!ArgUTF8(cx, args.get(0), name)) return false;
  CustomElementRegistryData* registry = RegistryOf(args.thisv());
  CustomElementDefinition* definition = DefinitionNamed(registry, name);
  if (definition) {
    // the constructor is of the window that defined it: wrapped for a caller in another compartment
    args.rval().setObject(*definition->mConstructor.get());
    return JS_WrapValue(cx, args.rval());
  }
  args.rval().setUndefined();
  return true;
}

NATIVE(CustomElementRegistry_getName) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  THIS_REGISTRY;
  CustomElementDefinition* definition =
      args.get(0).isObject() ? LookupCustomElementDefinition(RegistryOf(args.thisv()), js::UncheckedUnwrap(&args.get(0).toObject())) : nullptr;
  if (definition) return NewString(cx, definition->mType.data(), definition->mType.size(), args.rval());
  args.rval().setNull();
  return true;
}

// CustomElementRegistry::WhenDefined; its errors become a rejected promise, as for any WebIDL
// method that returns one.
NATIVE(CustomElementRegistry_whenDefined) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  // a promise operation: its receiver check rejects (Web IDL #dfn-create-operation-function)
  if (!IsCustomElementRegistry(args.thisv())) {
    ThrowNotImplementing(cx, args);
    JS::RootedValue error(cx);
    if (!JS_GetPendingException(cx, &error)) return false;
    JS_ClearPendingException(cx);
    JSObject* rejected = JS::CallOriginalPromiseReject(cx, error);
    if (!rejected) return false;
    args.rval().setObject(*rejected);
    return true;
  }
  CustomElementRegistryData* registry = RegistryOf(args.thisv());
  std::string name;
  if (!ArgUTF8(cx, args.get(0), name)) return false;
  JS::RootedObject promise(cx);
  if (!mrt_dom_is_custom_element_name(name.data(), name.size())) {
    ThrowNamedDOMException(cx, "SyntaxError", "'%s' is not a valid custom element name", name.c_str());
    JS::RootedValue exn(cx);
    if (!JS_GetPendingException(cx, &exn)) return false;
    JS_ClearPendingException(cx);
    promise = JS::CallOriginalPromiseReject(cx, exn);
  } else if (CustomElementDefinition* definition = DefinitionNamed(registry, name)) {
    JS::RootedValue ctor(cx, JS::ObjectValue(*definition->mConstructor.get()));
    if (!JS_WrapValue(cx, &ctor)) return false;
    promise = JS::CallOriginalPromiseResolve(cx, ctor);
  } else if (!registry) {
    // the registry of a window that is gone from this runtime: nothing will be defined
    promise = JS::NewPromiseObject(cx, nullptr);
  } else {
    auto it = registry->mWhenDefinedPromiseMap.find(name);
    if (it != registry->mWhenDefinedPromiseMap.end()) {
      promise = it->second.get();
    } else {
      promise = JS::NewPromiseObject(cx, nullptr);
      if (promise) registry->mWhenDefinedPromiseMap[name] = promise.get();
    }
  }
  // (a promise kept from a caller in another compartment is wrapped for this one)
  if (!promise || !JS_WrapObject(cx, &promise)) return false;
  args.rval().setObject(*promise);
  return true;
}

// CustomElementRegistry::Upgrade(nsINode&): an upgrade reaction for each custom element of the
// subtree whose name is defined.
NATIVE(CustomElementRegistry_upgrade) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  THIS_REGISTRY;
  AutoCEReaction ceReaction(cx);
  uint32_t root;
  if (!ArgNode(cx, args, 0, &root)) return false;
  for (uint32_t n = root; n; n = NextInSubtree(n, root)) {
    int32_t state = mrt_dom_ce_state(tJs->host, n);
    if (state <= CE_UNCUSTOMIZED) continue;
    if (CustomElementDefinition* definition = LookupCustomElementDefinitionFor(n)) {
      EnqueueUpgradeReaction(n, definition);
    }
  }
  args.rval().setUndefined();
  return true;
}

// __mrtNodeFlags(node): the node's arena flags (NodeFlag), -1 for a value that is not a node.
NATIVE(Global_mrtNodeFlags) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t node = NodeOf(args.get(0));
  args.rval().setInt32(node ? mrt_dom_node_flags(tJs->host, node) : -1);
  return true;
}
// __mrtScriptStarted(element, set): whether the element's "already started" flag is set in the
// arena (EL_SCRIPT_STARTED), setting it first when `set` is true; false for anything but an
// element. The arena's clones copy it (HTML's script cloning steps), whichever path clones.
NATIVE(Global_mrtScriptStarted) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t node = NodeOf(args.get(0));
  args.rval().setBoolean(node && mrt_dom_script_started(tJs->host, node, args.get(1).isTrue()));
  return true;
}
// The reflector of a new windowless document made for DOMImplementation `doc` (its associated
// document): in the global of `doc`'s window, the realm of the DOMImplementation, whichever
// window's method made it (Web IDL's current-realm outcome, webidl/current-realm.html).
static bool WrapForImplementation(JSContext* cx, uint32_t id, uint32_t doc, JS::MutableHandleValue rval) {
  JSObject* g = doc ? WindowGlobalForDoc(doc) : nullptr;
  if (!g || g == JS::CurrentGlobalOrNull(cx)) return Wrap(cx, id, rval);
  JS::RootedObject global(cx, g);
  {
    JSAutoRealm ar(cx, global);
    if (!Wrap(cx, id, rval)) return false;
  }
  return JS_WrapValue(cx, rval);
}

// __mrtSheet(op, ...): constructed style sheets for bridge.js's CSSStyleSheet. op 0 (text): a new
// sheet, its id; 1 (id, text): its new text; 2 (node, [ids]): a document's or shadow root's
// adoptedStyleSheets.
NATIVE(Global_mrtSheet) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  int op = args.get(0).isInt32() ? args.get(0).toInt32() : -1;
  args.rval().setUndefined();
  if (op == 0 || op == 1) {
    std::string css;
    if (!ArgUTF8(cx, args.get(op == 0 ? 1 : 2), css)) return false;
    if (op == 0) {
      args.rval().setNumber(double(mrt_dom_new_sheet(tJs->host, css.data(), css.size())));
    } else {
      mrt_dom_set_sheet(tJs->host, uint32_t(args.get(1).toNumber()), css.data(), css.size());
    }
    return true;
  }
  if (op == 2) {
    uint32_t node;
    if (!ArgNode(cx, args, 1, &node)) return false;
    std::vector<uint32_t> ids;
    if (args.get(2).isObject()) {
      JS::RootedObject list(cx, &args[2].toObject());
      uint32_t n = 0;
      if (!JS::GetArrayLength(cx, list, &n)) return false;
      for (uint32_t i = 0; i < n; i++) {
        JS::RootedValue v(cx);
        if (!JS_GetElement(cx, list, i, &v)) return false;
        if (v.isNumber()) ids.push_back(uint32_t(v.toNumber()));
      }
    }
    mrt_dom_set_adopted(tJs->host, node, ids.data(), ids.size());
    return true;
  }
  JS_ReportErrorASCII(cx, "__mrtSheet: bad op");
  return false;
}

// __mrtCssom(op, sheet, text, n): mrt_cssom_op for bridge.js's CSSStyleSheet; `sheet` is a <style>
// or <link> element, or a constructed sheet's id. The result string.
NATIVE(Global_mrtCssom) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  int32_t op = 0;
  if (!JS::ToInt32(cx, args.get(0), &op)) return false;
  uint32_t id = 0;
  int32_t owner = 0;
  if (args.get(1).isNumber()) {
    id = uint32_t(args.get(1).toNumber());
  } else {
    if (!ArgNode(cx, args, 1, &id)) return false;
    owner = 1;
  }
  std::string text;
  if (!args.get(2).isUndefined() && !ArgUTF8(cx, args.get(2), text)) return false;
  double n = 0;
  if (!JS::ToNumber(cx, args.get(3), &n)) return false;
  const char* out = nullptr;
  size_t len = 0;
  mrt_cssom_op(tJs->host, op, owner, id, text.data(), text.size(), n, &out, &len);
  return NewString(cx, out, len, args.rval());
}

// __mrtLinkSheet(link, url, css): a stylesheet <link>'s load ended, with the sheet's URL and text
// ("" if it failed);
// __mrtLinkSheet(link, null): it has no sheet. The text goes to the runtime's linked-sheet cache,
// outside the arena (SPEC decision 13).
NATIVE(Global_mrtLinkSheet) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t id;
  if (!ArgNode(cx, args, 0, &id)) return false;
  args.rval().setUndefined();
  if (args.get(1).isNull() || args.get(1).isUndefined()) {
    mrt_dom_link_sheet(tJs->host, id, nullptr, 0, nullptr, 0, 0);
    return true;
  }
  std::string url, css;
  if (!ArgUTF8(cx, args.get(1), url) || !ArgUTF8(cx, args.get(2), css)) return false;
  mrt_dom_link_sheet(tJs->host, id, url.data(), url.size(), css.data(), css.size(), 1);
  return true;
}

// __mrtParseDocument(html): DOMParser's parse of a text/html string, a new document.
NATIVE(Global_mrtParseDocument) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  std::string html;
  if (!ArgDOMString(cx, args.get(0), html)) return false;
  // with `true`, as a document whose scripts run (document.write's to document `doc`, the third
  // argument, whose "allow declarative shadow roots" it keeps), else as DOMParser does
  if (JS::ToBoolean(args.get(1))) {
    uint32_t doc = NodeOf(args.get(2));
    return Wrap(cx, mrt_dom_parse_written_document(tJs->host, doc, html.data(), html.size()), args.rval());
  }
  return Wrap(cx, mrt_dom_parse_document(tJs->host, html.data(), html.size()), args.rval());
}

static void ParserStopped(MrtJs* js, JS::HandleObject global, bool checkpoint);
// Drops document `doc`'s write state once nothing uses it.
static void EraseIdleWriteState(uint32_t doc) {
  auto it = tJs->writeStates.find(doc);
  if (it == tJs->writeStates.end()) return;
  const MrtJs::WriteState& st = it->second;
  if (!st.nesting && !st.ignore && !st.level && !st.blocked) tJs->writeStates.erase(it);
}
static void SetParserBlocked(uint32_t doc, uint32_t script);
static bool ResumeBlockedParser(JSContext* cx, uint32_t doc);

// __mrtWriteParser(op, doc, arg): document `doc`'s active parser, for prelude.js's document.open,
// write and close (host.rs's mrt_dom_write_parser has the ops). Op 2 takes the written text as `arg`
// and returns the limit to resume with; op 3 takes that limit, parses on, runs the stop's reactions
// for the document's window and returns the <script> element popped, or null.
NATIVE(Global_mrtWriteParser) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  int32_t op = args.get(0).isNumber() ? int32_t(args.get(0).toNumber()) : -1;
  uint32_t doc = NodeOf(args.get(1));
  // ops 6 and 7 (doc, delta): the script nesting level and the ignore-destructive-writes counter of
  // the document's write state (bridge.js's scriptNesting and ignoreWrites)
  if (op == 6 || op == 7) {
    if (doc) {
      MrtJs::WriteState& st = tJs->writeStates[doc];
      int32_t delta = args.get(2).isNumber() ? int32_t(args.get(2).toNumber()) : 0;
      (op == 6 ? st.nesting : st.ignore) += delta;
      if (op == 6 && delta > 0) st.points.push_back(uint32_t(mrt_dom_write_parser(tJs->host, 6, doc, "", 0, 0)));
      if (op == 6 && delta < 0 && !st.points.empty()) st.points.pop_back();
      EraseIdleWriteState(doc);
    }
    args.rval().setUndefined();
    return true;
  }
  // ops 8 to 10 (doc[, script]): the document's parser is blocked at `script`, or no longer with null;
  // the script it is blocked at, or null; the parser goes on unless it is blocked (bridge.js's
  // blockParser)
  if (op == 8) {
    if (doc) SetParserBlocked(doc, NodeOf(args.get(2)));
    args.rval().setUndefined();
    return true;
  }
  if (op == 9) {
    auto it = tJs->writeStates.find(doc);
    return Wrap(cx, it == tJs->writeStates.end() ? 0 : it->second.blocked, args.rval());
  }
  if (op == 10) {
    args.rval().setUndefined();
    return !doc || ResumeBlockedParser(cx, doc);
  }
  std::string html;
  uint32_t limit = op == 2 ? UINT32_MAX : 0;
  if (op == 2 && !ArgDOMString(cx, args.get(2), html)) return false;
  if (op == 3 && args.get(2).isNumber()) limit = uint32_t(args.get(2).toNumber());
  int64_t r = mrt_dom_write_parser(tJs->host, op, doc, html.data(), html.size(), limit);
  if (op != 3) {
    args.rval().setNumber(double(r));
    return true;
  }
  JS::RootedObject global(cx, WindowGlobalForDoc(doc));
  ParserStopped(tJs, global, tJs->callbackDepth == 0);
  if (r <= 0) {
    args.rval().setNull();
    return true;
  }
  return Wrap(cx, uint32_t(r), args.rval());
}

// Gives document `doc`, just loaded, the language of its response's Content-Language header `value`, if
// that is a string.
static bool SetLanguageFromHeader(JSContext* cx, uint32_t doc, JS::HandleValue value) {
  std::string language;
  if (!doc || !value.isString()) return true;
  if (!ArgUTF8(cx, value, language)) return false;
  mrt_dom_set_language_from_header(tJs->host, doc, language.data(), language.size());
  return true;
}

// __mrtParseXML(src, type, url, nullOnError): `src` as an XML document of MIME type `type` (DOMParser's
// XML types, XMLHttpRequest's responseXML), scripts not run; with `nullOnError`, null when it is not
// well-formed, else Gecko's error document.
NATIVE(Global_mrtParseXML) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  std::string src, type, url;
  if (!ArgUTF8(cx, args.get(0), src) || !ArgUTF8(cx, args.get(1), type) || !ArgUTF8(cx, args.get(2), url)) return false;
  uint32_t doc = mrt_dom_parse_typed_document(tJs->host, src.data(), src.size(), type.data(), type.size(), url.data(), url.size(),
                                              false, JS::ToBoolean(args.get(3)));
  if (!doc) {
    args.rval().setNull();
    return true;
  }
  return Wrap(cx, doc, args.rval());
}

// __mrtResponseDocument(bytes, type, url, html, nullOnError, language): an XMLHttpRequest response's document
// from its bytes, decoded by XHR's rules (B282): HTML when `html`, else XML of MIME type `type`; null
// for an XML one that is not well-formed with `nullOnError`. `language`: the response's
// Content-Language header, if it has one.
NATIVE(Global_mrtResponseDocument) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  std::vector<uint8_t> bytes;
  std::string type, url;
  if (!CopyUint8Array(args.get(0), bytes)) {
    JS_ReportErrorASCII(cx, "__mrtResponseDocument: bytes must be a Uint8Array");
    return false;
  }
  if (!ArgUTF8(cx, args.get(1), type) || !ArgUTF8(cx, args.get(2), url)) return false;
  uint32_t doc = mrt_dom_load_response_document(tJs->host, bytes.data(), bytes.size(), type.data(), type.size(), url.data(),
                                                url.size(), JS::ToBoolean(args.get(3)), JS::ToBoolean(args.get(4)));
  if (!SetLanguageFromHeader(cx, doc, args.get(5))) return false;
  if (!doc) {
    args.rval().setNull();
    return true;
  }
  return Wrap(cx, doc, args.rval());
}

// __mrtCEReactions(fn, thisArg, ...args): a bridge.js method made of several DOM changes (innerHTML,
// replaceChildren, ...) run as one [CEReactions] method: its reactions run once, after all of it.
// __mrtLink(node, which): a shadow root's host (LINK_HOST), an element's shadow root (LINK_SHADOW_ROOT)
// or a node's assigned slot (LINK_ASSIGNED_SLOT), whatever the shadow root's mode, for event dispatch
// in prelude.js (Gecko's GetParentTarget sees closed trees too) and ResizeObserver's flattened-tree
// depth in bridge.js. null for anything else.
NATIVE(Global_mrtLink) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t node = NodeOf(args.get(0));
  int32_t which = args.get(1).isInt32() ? args[1].toInt32() : -1;
  if (!node || (which != LINK_HOST && which != LINK_SHADOW_ROOT && which != LINK_ASSIGNED_SLOT)) {
    args.rval().setNull();
    return true;
  }
  return Wrap(cx, mrt_dom_link(tJs->host, node, which), args.rval());
}

NATIVE(Global_mrtCEReactions) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  AutoCEReaction ceReaction(cx);
  // restored before ceReaction runs the reactions (declared after it, so destroyed first)
  struct Restore {
    bool& flag;
    bool saved;
    ~Restore() { flag = saved; }
  } restore{tJs->ce.mInCompoundMethod, tJs->ce.mInCompoundMethod};
  tJs->ce.mInCompoundMethod = true;
  JS::RootedValueVector rest(cx);
  for (unsigned i = 2; i < args.length(); i++) {
    if (!rest.append(args[i])) return false;
  }
  return JS::Call(cx, args.get(1), args.get(0), rest, args.rval());
}

static const JSFunctionSpec kCustomElementRegistryFns[] = {
    JS_FN("define", CustomElementRegistry_define, 2, JSPROP_ENUMERATE),
    JS_FN("get", CustomElementRegistry_get, 1, JSPROP_ENUMERATE),
    JS_FN("getName", CustomElementRegistry_getName, 1, JSPROP_ENUMERATE),
    JS_FN("whenDefined", CustomElementRegistry_whenDefined, 1, JSPROP_ENUMERATE),
    JS_FN("upgrade", CustomElementRegistry_upgrade, 1, JSPROP_ENUMERATE),
    JS_FS_END};

// ---- console ----

// Gecko's FlushOutput (dom/console/Console.cpp): the text so far, if any, as one argument.
static bool FlushOutput(JSContext* aCx, JS::RootedValueVector& aSequence, std::string& aOutput) {
  if (!aOutput.empty()) {
    JS::RootedValue str(aCx);
    if (!NewString(aCx, aOutput.data(), aOutput.size(), &str) || !aSequence.append(str)) return false;
    aOutput.clear();
  }
  return true;
}

// Gecko's MakeFormatString: "%<integer>.<mantissa><ch>" for printf.
static std::string MakeFormatString(int32_t aInteger, int32_t aMantissa, char aCh) {
  std::string format = "%";
  if (aInteger >= 0) format += std::to_string(aInteger);
  if (aMantissa >= 0) format += "." + std::to_string(aMantissa);
  format += aCh;
  return format;
}

// Gecko's ProcessArguments (dom/console/Console.cpp): if there is more than one argument and the first
// is a non-empty string, it is a format string (%s, %d, %i, %f, %o, %O, %c, %%); what it does not use
// is appended. Styles (%c) take their argument and are dropped: the mini runtime's console is text.
// Works on UTF-8 bytes; '%' and digits are ASCII, so a multi-byte character is copied untouched.
static bool ProcessArguments(JSContext* aCx, const JS::CallArgs& aData, JS::RootedValueVector& aSequence) {
  if (aData.length() == 0) return true;
  auto appendAll = [&]() {
    for (unsigned i = 0; i < aData.length(); i++)
      if (!aSequence.append(aData[i])) return false;
    return true;
  };
  if (aData.length() == 1 || !aData[0].isString()) return appendAll();
  std::string string;
  if (!ArgUTF8(aCx, aData[0], string)) return false;
  if (string.empty()) return appendAll();

  std::string output;
  unsigned index = 1;
  size_t start = 0, end = string.size();
  while (start != end) {
    if (string[start] != '%') {
      output += string[start++];
      continue;
    }
    ++start;
    if (start == end) {
      output += '%';
      break;
    }
    if (string[start] == '%') {
      output += string[start++];
      continue;
    }
    std::string tmp = "%";
    int32_t integer = -1, mantissa = -1;
    // Let's parse %<number>.<number> for %d and %f
    if (string[start] >= '0' && string[start] <= '9') {
      integer = 0;
      do {
        integer = integer * 10 + string[start] - '0';
        tmp += string[start++];
      } while (start != end && string[start] >= '0' && string[start] <= '9');
    }
    if (start == end) {
      output += tmp;
      break;
    }
    if (string[start] == '.') {
      tmp += string[start++];
      if (start == end) {
        output += tmp;
        break;
      }
      // '.' must be followed by a number.
      if (string[start] < '0' || string[start] > '9') {
        output += tmp;
        continue;
      }
      mantissa = 0;
      do {
        mantissa = mantissa * 10 + string[start] - '0';
        tmp += string[start++];
      } while (start != end && string[start] >= '0' && string[start] <= '9');
      if (start == end) {
        output += tmp;
        break;
      }
    }
    char ch = string[start];
    tmp += ch;
    ++start;
    switch (ch) {
      case 'o':
      case 'O': {
        if (!FlushOutput(aCx, aSequence, output)) return false;
        JS::RootedValue v(aCx);
        if (index < aData.length()) v = aData[index++];
        if (!aSequence.append(v)) return false;
        break;
      }
      case 'c':
        if (!FlushOutput(aCx, aSequence, output)) return false;
        if (index < aData.length()) index++;  // the style, not shown in text
        break;
      case 's':
        if (index < aData.length()) {
          std::string v;
          if (!ArgUTF8(aCx, aData[index++], v)) return false;
          output += v;
        }
        break;
      case 'd':
      case 'i':
        if (index < aData.length()) {
          JS::RootedValue value(aCx, aData[index++]);
          if (value.isBigInt()) {
            std::string v;
            if (!ArgUTF8(aCx, value, v)) return false;
            output += v;
            break;
          }
          int32_t v;
          if (!JS::ToInt32(aCx, value, &v)) return false;
          char buf[64];
          snprintf(buf, sizeof(buf), MakeFormatString(integer, mantissa, 'd').c_str(), v);
          output += buf;
        }
        break;
      case 'f':
        if (index < aData.length()) {
          JS::RootedValue value(aCx, aData[index++]);
          double v;
          if (!JS::ToNumber(aCx, value, &v)) return false;
          if (std::isnan(v)) {
            output += "NaN";  // nspr returns "nan", but we want to expose it as "NaN"
          } else {
            char buf[512];
            snprintf(buf, sizeof(buf), MakeFormatString(integer, std::min(mantissa, 15), 'f').c_str(), v);
            output += buf;
          }
        }
        break;
      default:
        output += tmp;
        break;
    }
  }
  if (!FlushOutput(aCx, aSequence, output)) return false;
  // The rest of the array, if unused by the format string.
  for (; index < aData.length(); ++index)
    if (!aSequence.append(aData[index])) return false;
  return true;
}

// console.log and the others: the arguments after Gecko's format processing, each converted to a
// string and joined with spaces, as Firefox's stored console events read; an argument's stack on the
// lines after (as Firefox's console shows an Error's).
//
// A conversion that throws, as that of a window of another origin does, does not reach the page, as Gecko
// processes the arguments after the call: such an argument reads "[object Object]", and a call whose format
// string fails writes nothing. A script that is being ended has no exception and stops here.
NATIVE(Console_log) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  JS::RootedValueVector values(cx);
  if (!ProcessArguments(cx, args, values)) {
    if (!JS_IsExceptionPending(cx)) return false;
    JS_ClearPendingException(cx);
    return true;
  }
  std::string line, part, stacks;
  for (size_t i = 0; i < values.length(); i++) {
    if (!ArgUTF8(cx, values[i], part)) {
      if (!JS_IsExceptionPending(cx)) return false;
      JS_ClearPendingException(cx);
      part = "[object Object]";
    }
    if (i) line += ' ';
    line += part;
    // any argument with a string `stack` (there is no public test for an Error object)
    if (values[i].isObject()) {
      JS::RootedObject obj(cx, &values[i].toObject());
      JS::RootedValue stack(cx);
      if (JS_GetProperty(cx, obj, "stack", &stack) && stack.isString() && ArgUTF8(cx, stack, part)) stacks += "\n" + part;
      JS_ClearPendingException(cx);
    }
  }
  line += stacks;
  mrt_console(tJs->host, line.data(), line.size());
  return true;
}

// A promise rejected with no handler: its reason on the console, as Firefox's "Uncaught (in
// promise)". Printed when the rejection happens, so a handler added later (rare) still shows it.
// Gecko's CycleCollectedJSContext::PromiseRejectionTrackerCallback with PromiseDebugging's
// AddUncaughtRejection and AddConsumedRejection: an unhandled rejection is queued, not reported;
// if a handler is attached before the queue is flushed (FlushRejections, after the task's
// microtasks) it is taken off again. A promise handled after its unhandledrejection event gets a
// rejectionhandled event.
static void RejectionTracker(JSContext* cx, bool mutedErrors, JS::HandleObject promise,
                             JS::PromiseRejectionHandlingState state, void* data) {
  MrtJs* js = tJs;
  if (!js) return;
  auto remove = [&](std::vector<std::unique_ptr<JS::PersistentRootedObject>>& list) {
    for (auto& p : list)
      if (p && p->get() == promise) {
        p.reset();
        return true;
      }
    return false;
  };
  if (state == JS::PromiseRejectionHandlingState::Unhandled) {
    js->uncaught.push_back(std::make_unique<JS::PersistentRootedObject>(cx, promise));
    if (!mutedErrors) js->aboutToBeNotified.push_back(std::make_unique<JS::PersistentRootedObject>(cx, promise));
    return;
  }
  remove(js->uncaught);
  if (remove(js->aboutToBeNotified)) return;
  uint64_t id = JS::GetPromiseID(promise);
  for (auto& pending : js->pendingUnhandled)
    if (pending == id) {
      pending = 0;
      if (!mutedErrors) js->rejectionHandled.push_back(std::make_unique<JS::PersistentRootedObject>(cx, promise));
      return;
    }
}

// Fires a PromiseRejectionEvent of `type` at the window the promise belongs to.
//
// Calls __mrt.rejectionEvent(type, promise, reason) in the prelude of the promise's own global,
// inside its realm, as Gecko's NotifyUnhandledRejections dispatches at promise->GetParentObject():
// a frame's promise at the frame's window, whose compartment may not be the page's (another origin,
// or another site with FRAMES_IN_PAGE=1: calling the page's function with it aborted the runtime,
// B335). A global without the prelude (the debugger's) gets no event.
static void FireRejectionEvent(MrtJs* js, const char* type, JS::HandleObject promise) {
  JSContext* cx = js->cx;
  JSAutoRealm ar(cx, promise);
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  JS::RootedValue mrt(cx), fn(cx), rval(cx);
  if (!JS_GetProperty(cx, global, "__mrt", &mrt) || !mrt.isObject()) return;
  JS::RootedObject mrtObj(cx, &mrt.toObject());
  if (!JS_GetProperty(cx, mrtObj, "rejectionEvent", &fn) || !fn.isObject()) return;
  JS::RootedValueArray<3> args(cx);
  JSString* t = JS_NewStringCopyZ(cx, type);
  if (!t) return;
  args[0].setString(t);
  args[1].setObject(*promise);
  args[2].set(JS::GetPromiseResult(promise));
  if (!JS_CallFunctionValue(cx, mrtObj, fn, args, &rval)) JS_ClearPendingException(cx);
}

// Queues __mrtRejectionTask(kind) as a 0 ms task in the prelude's own timer queue
// (__mrt.queueTask), behind the timers already due: Gecko dispatches NotifyUnhandledRejections to
// the event loop, and a setTimeout(0) the script made runs before it.
static void QueueRejectionTask(MrtJs* js, int kind) {
  JSContext* cx = js->cx;
  JS::RootedObject global(cx, *js->global);
  JSAutoRealm ar(cx, global);
  JS::RootedValue mrt(cx), queue(cx), task(cx), rval(cx);
  if (!JS_GetProperty(cx, global, "__mrt", &mrt) || !mrt.isObject()) return;
  JS::RootedObject mrtObj(cx, &mrt.toObject());
  if (!JS_GetProperty(cx, mrtObj, "queueTask", &queue) || !queue.isObject() ||
      !JS_GetProperty(cx, global, "__mrtRejectionTask", &task)) {
    return;
  }
  JS::RootedValueArray<2> args(cx);
  args[0].set(task);
  args[1].setInt32(kind);
  if (!JS_CallFunctionValue(cx, mrtObj, queue, args, &rval)) JS_ClearPendingException(cx);
}

// At the end of a task, after its microtasks. Gecko's FlushRejections, which is dispatched when the
// first rejection is queued and so runs before anything the task queued: every rejection still
// uncaught is reported on the console (PromiseDebugging::FlushUncaughtRejections). The
// unhandledrejection events (NotifyUnhandledRejections, dispatched at AfterProcessMicrotasks) and
// rejectionhandled events become tasks of their own; whether a page cancels the event does not
// change the console report, as in Gecko.
static void FlushRejections(MrtJs* js) {
  JSContext* cx = js->cx;
  auto uncaught = std::move(js->uncaught);
  js->uncaught.clear();
  for (auto& p : uncaught) {
    if (!p) continue;
    JS::AutoSaveExceptionState saved(cx);
    // the reason is read in the promise's realm (Gecko's ReportRejectedPromise): a frame's may be
    // in another compartment
    JS::RootedObject promise(cx, *p);
    JSAutoRealm ar(cx, promise);
    JS::RootedValue reason(cx, JS::GetPromiseResult(promise));
    std::string line = "uncaught (in promise): ", part;
    if (ArgUTF8(cx, reason, part)) line += part;
    JS::RootedValue stack(cx);
    if (reason.isObject()) {
      JS::RootedObject obj(cx, &reason.toObject());
      if (JS_GetProperty(cx, obj, "stack", &stack) && stack.isString() && ArgUTF8(cx, stack, part)) line += "\n" + part;
    }
    JS_ClearPendingException(cx);
    mrt_console(js->host, line.data(), line.size());
  }
  auto notify = std::move(js->aboutToBeNotified);
  js->aboutToBeNotified.clear();
  if (std::any_of(notify.begin(), notify.end(), [](auto& p) { return bool(p); })) {
    js->notifyBatches.push_back(std::move(notify));
    QueueRejectionTask(js, 0);
  }
  if (!js->rejectionHandled.empty()) {
    js->handledBatches.push_back(std::move(js->rejectionHandled));
    js->rejectionHandled.clear();
    QueueRejectionTask(js, 1);
  }
}

static void MicrotaskCheckpoint(MrtJs* js);

// __mrtEnterCallback() and __mrtLeaveCallback(): around page code the glue calls (Gecko's
// nsAutoMicroTask and CallbackObject::CallSetup, EnterMicroTask and LeaveMicroTask). When the
// outermost one returns there is a microtask checkpoint (HTML's "clean up after running script").
NATIVE(Global_mrtEnterCallback) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  tJs->callbackDepth++;
  return true;
}

// (not timed: the microtask checkpoint runs the page's scripts, whose own natives are timed)
static bool Global_mrtLeaveCallback(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  MrtJs* js = tJs;
  if (js->callbackDepth > 0 && --js->callbackDepth == 0) MicrotaskCheckpoint(js);
  return true;
}

// __mrtRejectionTask(kind): the task FlushRejections queued. 0: NotifyUnhandledRejections::Run for
// the oldest batch, the cancelable unhandledrejection event for each promise still unhandled, which
// then waits for rejectionhandled; 1: the oldest batch of rejectionhandled events.
NATIVE(Global_mrtRejectionTask) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  MrtJs* js = tJs;
  int kind = args.get(0).isInt32() ? args.get(0).toInt32() : 0;
  auto& batches = kind == 0 ? js->notifyBatches : js->handledBatches;
  if (batches.empty()) return true;
  auto batch = std::move(batches.front());
  batches.pop_front();
  for (auto& p : batch) {
    if (!p) continue;
    JS::RootedObject promise(cx, *p);
    if (kind == 1) {
      FireRejectionEvent(js, "rejectionhandled", promise);
      continue;
    }
    if (!JS::GetPromiseIsHandled(promise)) FireRejectionEvent(js, "unhandledrejection", promise);
    // still unhandled after the event: a later handler gets rejectionhandled
    if (!JS::GetPromiseIsHandled(promise)) js->pendingUnhandled.push_back(JS::GetPromiseID(promise));
  }
  js->pendingUnhandled.erase(std::remove(js->pendingUnhandled.begin(), js->pendingUnhandled.end(), 0),
                             js->pendingUnhandled.end());
  return true;
}

// __mrtStyle(op, cssText, name, value, important): mrt_style_op for the prelude's element.style;
// the result string, or null when a set or remove changed nothing.
NATIVE(Global_mrtStyle) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  int32_t op = 0;
  if (!JS::ToInt32(cx, args.get(0), &op)) return false;
  std::string css, name, value;
  if (!ArgUTF8(cx, args.get(1), css) || !ArgUTF8(cx, args.get(2), name) || !ArgUTF8(cx, args.get(3), value)) return false;
  const char* out = nullptr;
  size_t len = 0;
  int32_t r = mrt_style_op(tJs->host, op, css.data(), css.size(), name.data(), name.size(), value.data(), value.size(),
                           JS::ToBoolean(args.get(4)), &out, &len);
  if (!r) {
    args.rval().setNull();
    return true;
  }
  return NewString(cx, out, len, args.rval());
}

// __mrtComputed(op, element, pseudo, name): mrt_dom_computed_style for the prelude's getComputedStyle;
// the element is ignored for ops 1 to 8. Op 3 takes the CSS animation events, op 5 flushes every
// document, op 6 is a refresh tick's time, op 7 whether an animation runs, op 8 getAnimations(), op 9
// an SVG element's geometry (bridge.js, SVGGraphicsElement), op 11 an element's client rectangles
// (bridge.js, getClientRects), op 13 where a mouse event is from an element (bridge.js, keepOffsetBase),
// ops 14 to 17 and 19 the active view transition, what it captures and its animations, op 20 the
// document's @view-transition rule (bridge.js, view transitions), op 18 a CSS animation's keyframes,
// op 21 cancels a CSS animation or transition, op 22 is a CSS animation's playState, op 23 is op 0 with
// the animations of Element.animate() that are in effect, op 24 the value that commitStyles() writes, op 25
// whether an element is visible for sure, with no layout (bridge.js, the focus fixup).
NATIVE(Global_mrtComputed) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  int32_t op = 0;
  if (!JS::ToInt32(cx, args.get(0), &op)) return false;
  uint32_t id = 0;
  if ((op == 0 || op == 9 || op == 11 || (op >= 13 && op <= 26)) && !ArgNode(cx, args, 1, &id)) return false;
  std::string pseudo, name;
  if (!ArgUTF8(cx, args.get(2), pseudo) || !ArgUTF8(cx, args.get(3), name)) return false;
  const char* out = nullptr;
  size_t len = 0;
  mrt_dom_computed_style(tJs->host, id, op, pseudo.data(), pseudo.size(), name.data(), name.size(), &out, &len);
  if (op != 3 && op != 8 && op != 16) return NewString(cx, out, len, args.rval());
  // Animation rows are data from the style thread whose first member is a node id: each becomes
  // the node's ordinary reflector in this realm, including cross-compartment wrapping for a frame
  // window. Op 3's rows are the events, op 16's the captured elements; op 8's are `[doc, rows]` per document.
  JS::RootedValue text(cx), parsed(cx);
  if (!NewString(cx, out, len, &text)) return false;
  JS::RootedString json(cx, text.toString());
  if (!JS_ParseJSON(cx, json, &parsed)) return false;
  auto wrapRows = [cx](JS::HandleObject rows) {
    uint32_t count = 0;
    if (!JS::GetArrayLength(cx, rows, &count)) return false;
    for (uint32_t i = 0; i < count; ++i) {
      JS::RootedValue item(cx), idValue(cx), node(cx);
      if (!JS_GetElement(cx, rows, i, &item)) return false;
      JS::RootedObject row(cx, &item.toObject());
      if (!JS_GetElement(cx, row, 0, &idValue)) return false;
      uint32_t id = 0;
      if (!JS::ToUint32(cx, idValue, &id) || !Wrap(cx, id, &node) || !JS_SetElement(cx, row, 0, node)) return false;
    }
    return true;
  };
  JS::RootedObject rows(cx, &parsed.toObject());
  if (op != 8) {
    if (!wrapRows(rows)) return false;
  } else {
    uint32_t docs = 0;
    if (!JS::GetArrayLength(cx, rows, &docs)) return false;
    for (uint32_t i = 0; i < docs; ++i) {
      JS::RootedValue item(cx), inner(cx);
      if (!JS_GetElement(cx, rows, i, &item)) return false;
      JS::RootedObject pair(cx, &item.toObject());
      if (!JS_GetElement(cx, pair, 1, &inner)) return false;
      JS::RootedObject innerRows(cx, &inner.toObject());
      if (!wrapRows(innerRows)) return false;
    }
  }
  args.rval().set(parsed);
  return true;
}

// __mrtBridge(request): the request (a JSON string) to Firefox through the driver, the reply string
// back. The JS side (glue/bridge.js) makes and reads the JSON.
static bool BridgeRequest(JSContext* cx, unsigned argc, JS::Value* vp, bool checkpoint) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  std::string req;
  if (!ArgUTF8(cx, args.get(0), req)) return false;
  const char* out = nullptr;
  size_t len = 0;
  OutsideScript waiting;
  if (!mrt_bridge(tJs->host, req.data(), req.size(), checkpoint, &out, &len)) {
    JS_ReportErrorUTF8(cx, "no bridge to Firefox");
    return false;
  }
  return NewString(cx, out, len, args.rval());
}

NATIVE(Global_mrtBridge) {
  return BridgeRequest(cx, argc, vp, false);
}

NATIVE(Global_mrtCheckpointBridge) {
  return BridgeRequest(cx, argc, vp, true);
}

static bool Global_mrtCheckpointServicesOrigin(JSContext* cx, unsigned argc, JS::Value* vp);

// ---- the tables ----

static const JSPropertySpec kNodeProps[] = {
    JS_PSG("parentNode", Node_parentNode, JSPROP_ENUMERATE),
    JS_PSG("parentElement", Node_parentElement, JSPROP_ENUMERATE),
    JS_PSG("firstChild", Node_firstChild, JSPROP_ENUMERATE),
    JS_PSG("lastChild", Node_lastChild, JSPROP_ENUMERATE),
    JS_PSG("nextSibling", Node_nextSibling, JSPROP_ENUMERATE),
    JS_PSG("previousSibling", Node_previousSibling, JSPROP_ENUMERATE),
    JS_PSG("nodeType", Node_nodeType, JSPROP_ENUMERATE),
    JS_PSG("nodeName", Node_nodeName, JSPROP_ENUMERATE),
    JS_PSGS("textContent", Node_textContent, Node_set_textContent, JSPROP_ENUMERATE),
    JS_PSG("childNodes", Node_childNodes, JSPROP_ENUMERATE),
    JS_PSG("ownerDocument", Node_ownerDocument, JSPROP_ENUMERATE),
    JS_PSG("isConnected", Node_isConnected, JSPROP_ENUMERATE),
    JS_PS_END};
static const JSPropertySpec kSlottableProps[] = {
    JS_PSG("assignedSlot", Slottable_assignedSlot, JSPROP_ENUMERATE), JS_PS_END};
static const JSFunctionSpec kNodeFns[] = {
    JS_FN("appendChild", Node_appendChild, 1, JSPROP_ENUMERATE),
    JS_FN("insertBefore", Node_insertBefore, 2, JSPROP_ENUMERATE),
    JS_FN("removeChild", Node_removeChild, 1, JSPROP_ENUMERATE),
    JS_FN("hasChildNodes", Node_hasChildNodes, 0, JSPROP_ENUMERATE),
    JS_FN("cloneNode", Node_cloneNode, 0, JSPROP_ENUMERATE),
    JS_FN("contains", Node_contains, 1, JSPROP_ENUMERATE),
    JS_FN("getRootNode", Node_getRootNode, 0, JSPROP_ENUMERATE),
    JS_FS_END};

// ParentNode members shared by Element and Document.
static const JSPropertySpec kParentNodeProps[] = {
    JS_PSG("children", Element_children, JSPROP_ENUMERATE),
    JS_PSG("firstElementChild", Element_firstElementChild, JSPROP_ENUMERATE),
    JS_PSG("lastElementChild", Element_lastElementChild, JSPROP_ENUMERATE),
    JS_PSG("childElementCount", Element_childElementCount, JSPROP_ENUMERATE),
    JS_PS_END};
static const JSFunctionSpec kParentNodeFns[] = {
    JS_FN("querySelector", ParentNode_querySelector, 1, JSPROP_ENUMERATE),
    JS_FN("querySelectorAll", ParentNode_querySelectorAll, 1, JSPROP_ENUMERATE),
    JS_FS_END};

static const JSPropertySpec kElementProps[] = {
    JS_PSG("tagName", Element_tagName, JSPROP_ENUMERATE),
    JS_PSG("localName", Element_localName, JSPROP_ENUMERATE),
    JS_PSG("namespaceURI", Element_namespaceURI, JSPROP_ENUMERATE),
    JS_PSG("prefix", Element_prefix, JSPROP_ENUMERATE),
    JS_PSGS("id", Element_id, Element_set_id, JSPROP_ENUMERATE),
    JS_PSGS("className", Element_className, Element_set_className, JSPROP_ENUMERATE),
    JS_PSG("nextElementSibling", Element_nextElementSibling, JSPROP_ENUMERATE),
    JS_PSG("previousElementSibling", Element_previousElementSibling, JSPROP_ENUMERATE),
    JS_PSG("shadowRoot", Element_shadowRoot, JSPROP_ENUMERATE),
    JS_PSG("assignedSlot", Slottable_assignedSlot, JSPROP_ENUMERATE),
    JS_PS_END};
static const JSFunctionSpec kElementFns[] = {
    JS_FN("attachShadow", Element_attachShadow, 1, JSPROP_ENUMERATE),
    JS_FN("getAttribute", Element_getAttribute, 1, JSPROP_ENUMERATE),
    JS_FN("getAttributeNames", Element_getAttributeNames, 0, JSPROP_ENUMERATE),
    JS_FN("setAttribute", Element_setAttribute, 2, JSPROP_ENUMERATE),
    JS_FN("removeAttribute", Element_removeAttribute, 1, JSPROP_ENUMERATE),
    JS_FN("hasAttribute", Element_hasAttribute, 1, JSPROP_ENUMERATE),
    JS_FN("getAttributeNS", Element_getAttributeNS, 2, JSPROP_ENUMERATE),
    JS_FN("setAttributeNS", Element_setAttributeNS, 3, JSPROP_ENUMERATE),
    JS_FN("removeAttributeNS", Element_removeAttributeNS, 2, JSPROP_ENUMERATE),
    JS_FN("hasAttributeNS", Element_hasAttributeNS, 2, JSPROP_ENUMERATE),
    JS_FN("hasAttributes", Element_hasAttributes, 0, JSPROP_ENUMERATE),
    JS_FN("matches", Element_matches, 1, JSPROP_ENUMERATE),
    JS_FN("webkitMatchesSelector", Element_matches, 1, JSPROP_ENUMERATE),
    JS_FN("closest", Element_closest, 1, JSPROP_ENUMERATE),
    JS_FN("getBoundingClientRect", Element_getBoundingClientRect, 0, JSPROP_ENUMERATE),
    JS_FS_END};
// HTMLElement: the offset* members.
static const JSPropertySpec kHTMLElementProps[] = {
    JS_PSG("offsetParent", Element_offsetParent, JSPROP_ENUMERATE),
    JS_PSG("offsetLeft", Element_offsetLeft, JSPROP_ENUMERATE),
    JS_PSG("offsetTop", Element_offsetTop, JSPROP_ENUMERATE),
    JS_PSG("offsetWidth", Element_offsetWidth, JSPROP_ENUMERATE),
    JS_PSG("offsetHeight", Element_offsetHeight, JSPROP_ENUMERATE),
    JS_PS_END};

static const JSPropertySpec kCharacterDataProps[] = {
    JS_PSGS("data", Node_textContent, CharacterData_set_data, JSPROP_ENUMERATE),
    JS_PSG("length", CharacterData_length, JSPROP_ENUMERATE),
    JS_PSG("nextElementSibling", Element_nextElementSibling, JSPROP_ENUMERATE),
    JS_PSG("previousElementSibling", Element_previousElementSibling, JSPROP_ENUMERATE),
    JS_PS_END};

static const JSPropertySpec kDocumentProps[] = {
    JS_PSG("documentElement", Document_documentElement, JSPROP_ENUMERATE),
    JS_PSG("body", Document_body, JSPROP_ENUMERATE),
    JS_PSG("head", Document_head, JSPROP_ENUMERATE),
    JS_PSG("doctype", Document_doctype, JSPROP_ENUMERATE),
    JS_PSG("compatMode", Document_compatMode, JSPROP_ENUMERATE),
    JS_PSG("characterSet", Document_characterSet, JSPROP_ENUMERATE),
    JS_PSG("charset", Document_characterSet, JSPROP_ENUMERATE),
    JS_PSG("inputEncoding", Document_characterSet, JSPROP_ENUMERATE),
    JS_PSG("contentType", Document_contentType, JSPROP_ENUMERATE),
    JS_PS_END};
static const JSPropertySpec kDocumentTypeProps[] = {
    JS_PSG("name", DocumentType_name, JSPROP_ENUMERATE),
    JS_PSG("publicId", DocumentType_publicId, JSPROP_ENUMERATE),
    JS_PSG("systemId", DocumentType_systemId, JSPROP_ENUMERATE),
    JS_PS_END};
static const JSPropertySpec kProcessingInstructionProps[] = {
    JS_PSG("target", DocumentType_name, JSPROP_ENUMERATE),
    JS_PS_END};
static const JSFunctionSpec kDocumentFns[] = {
    JS_FN("getElementById", Document_getElementById, 1, JSPROP_ENUMERATE),
    JS_FN("createElement", Document_createElement, 1, JSPROP_ENUMERATE),
    JS_FN("createElementNS", Document_createElementNS, 2, JSPROP_ENUMERATE),
    JS_FN("createTextNode", Document_createTextNode, 1, JSPROP_ENUMERATE),
    JS_FN("createComment", Document_createComment, 1, JSPROP_ENUMERATE),
    JS_FN("createDocumentFragment", Document_createDocumentFragment, 0, JSPROP_ENUMERATE),
    JS_FN("createCDATASection", Document_createCDATASection, 1, JSPROP_ENUMERATE),
    JS_FN("createProcessingInstruction", Document_createProcessingInstruction, 2, JSPROP_ENUMERATE),
    JS_FN("importNode", Document_importNode, 1, JSPROP_ENUMERATE),
    JS_FN("adoptNode", Document_adoptNode, 1, JSPROP_ENUMERATE),
    JS_FS_END};

static const JSFunctionSpec kConsoleFns[] = {
    JS_FN("log", Console_log, 0, JSPROP_ENUMERATE),
    JS_FN("info", Console_log, 0, JSPROP_ENUMERATE),
    JS_FN("warn", Console_log, 0, JSPROP_ENUMERATE),
    JS_FN("error", Console_log, 0, JSPROP_ENUMERATE),
    JS_FS_END};

// ---- module scripts (js/loader/ModuleLoaderBase.cpp, dom/script/ModuleLoader.cpp) ----
//
// Gecko's module loader, reduced to one global and to fetches that complete at once. Gecko fetches
// each module on the network and resumes the graph's loading when the fetch completes; the mini
// runtime's fetches go through the bridge, which blocks. So a graph finishes loading inside
// StartFetchingModuleDependencies: LoadRequestedModules (its callback form, which Gecko uses for
// chrome modules and workers) queues the static imports HostLoadImportedModule is asked for, and
// they are fetched and compiled depth first, the imports of each module fetched together
// (LoadImportGroup) as Gecko's run in parallel. A dynamic import() completes in a later task, as
// Gecko's does from the network: DynamicImportTask, which __mrt.startImport queues. In the HTTP viewer
// that hook first loads the graph beside the page's other work (bridge.js). The script element's side
// (when a module script runs, its load and error events) is in prelude.js; fetching and URL parsing
// are __mrt.fetchModule and __mrt.resolveURL there, the bridge's versions in bridge.js.
// No import maps, no module preloading; JavaScript and JSON modules only. A script element's integrity
// is checked where its module is fetched (__mrt.fetchModule).

// The current window's key of a module in the map. The map is the runtime's, for all its windows: those of
// one origin share a compartment and its modules, while a window of another origin, or of an opaque one,
// needs records of its own, because the engine links no module to one of another compartment. A record
// keeps its compartment alive, so that the address names no other one later.
static std::string ModuleMapKey(JSContext* cx, const std::string& aURI, JS::ModuleType aType) {
  std::string key = std::to_string(uint32_t(aType)) + " " + aURI;
  JSObject* global = JS::CurrentGlobalOrNull(cx);
  JSObject* page = tJs->global ? tJs->global->get() : nullptr;
  if (global && page && JS::GetCompartment(global) != JS::GetCompartment(page)) {
    key += "\n" + std::to_string(uintptr_t(JS::GetCompartment(global)));
  }
  return key;
}

// ModuleLoadRequest, the part a request needs while it is handled: what kind of load it is, its
// URL and type, whether it is fetched with credentials also from another origin, and the module script
// once fetched.
struct ModuleLoadRequest {
  enum class Kind { TopLevel, StaticImport, DynamicImport };
  Kind mKind;
  std::string mURI;
  JS::ModuleType mModuleType = JS::ModuleType::JavaScript;
  bool mWithCredentials = false;
  ModuleScript* mModuleScript = nullptr;
  bool mErrored = false;
  bool IsTopLevel() const { return mKind == Kind::TopLevel; }
  bool IsDynamicImport() const { return mKind == Kind::DynamicImport; }
};

// Calls __mrt[aName](args) (prelude.js or bridge.js).
static bool CallMrtHook(JSContext* cx, const char* aName, const JS::HandleValueArray& aArgs,
                        JS::MutableHandleValue aRval) {
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  JS::RootedValue mrt(cx);
  if (!global || !JS_GetProperty(cx, global, "__mrt", &mrt) || !mrt.isObject()) return false;
  JS::RootedObject mrtObj(cx, &mrt.toObject());
  return JS_CallFunctionName(cx, mrtObj, aName, aArgs, aRval);
}

// The document's base URL (__mrt.baseURL): that of an import from code without a ScriptFetchInfo.
static std::string DocumentBaseURL(JSContext* cx) {
  JS::RootedValue rval(cx);
  std::string out;
  if (!CallMrtHook(cx, "baseURL", JS::HandleValueArray::empty(), &rval) || !ArgUTF8(cx, rval, out)) {
    JS_ClearPendingException(cx);
    return "about:blank";
  }
  return out;
}

// GetScriptFetchInfoOrNull: the fetch info of a module or classic script, or of the one whose eval or
// new Function compiled `aScript`. Event handler attributes and javascript: URLs have none, as in Gecko.
static ScriptFetchInfo* GetScriptFetchInfoOrNull(JSContext* aCx, JSScript* aScript) {
  if (!aScript) return nullptr;
  JS::Value priv = JS::GetScriptPrivate(aScript);
  if (priv.isUndefined()) return nullptr;
  auto* info = static_cast<ScriptFetchInfo*>(priv.toPrivate());
  if (info->mRestored.empty()) return info;
  // (what eval or new Function made in the program counts its own lines: the engine names it
  // "<program> line N > eval", with the line that made it)
  uint32_t line = JS_GetScriptBaseLineNumber(aCx, aScript);
  const char* name = JS_GetScriptFilename(aScript);
  const std::string made = info->mProgramName + " line ";
  if (name && !strncmp(name, made.c_str(), made.size())) line = uint32_t(strtoul(name + made.size(), nullptr, 10));
  for (const ScriptFetchInfo::Lines& lines : info->mRestored) {
    if (line >= lines.mFirst && line <= lines.mLast) return lines.mInfo;
  }
  return nullptr;
}

// ResolveError (js/loader/ResolveResult.h), without the import map ones.
enum class ResolveError { None, Failure, InvalidBareSpecifier };

// ImportMap::ResolveModuleSpecifier with no import map, that is ResolveURLLikeModuleSpecifier: a
// specifier starting with "/", "./" or "../" is parsed against the base URL, any other one as an
// absolute URL; one that is neither is a bare specifier (InvalidBareSpecifier). __mrt.resolveURL
// (spec, base) answers null for a failure (base null: absolute only).
static ResolveError ResolveModuleSpecifier(JSContext* cx, const std::string& aBaseURL, const std::string& aSpecifier,
                                           std::string& aOut) {
  auto startsWith = [&](const char* p) { return aSpecifier.compare(0, strlen(p), p) == 0; };
  bool relative = startsWith("/") || startsWith("./") || startsWith("../");
  JS::RootedValueArray<2> args(cx);
  JS::RootedValue rval(cx);
  if (!NewString(cx, aSpecifier.data(), aSpecifier.size(), args[0])) return ResolveError::Failure;
  if (relative) {
    if (!NewString(cx, aBaseURL.data(), aBaseURL.size(), args[1])) return ResolveError::Failure;
  } else {
    args[1].setNull();
  }
  if (!CallMrtHook(cx, "resolveURL", args, &rval) || !rval.isString() || !ArgUTF8(cx, rval, aOut)) {
    JS_ClearPendingException(cx);
    return relative ? ResolveError::Failure : ResolveError::InvalidBareSpecifier;
  }
  return ResolveError::None;
}

// HandleResolveFailure: the TypeError, with dom.properties' messages (ResolveErrorInfo::GetString).
static void HandleResolveFailure(JSContext* cx, ScriptFetchInfo* aFetchInfo, const std::string& aSpecifier,
                                 ResolveError aError, uint32_t aLineNumber, JS::ColumnNumberOneOrigin aColumnNumber,
                                 JS::MutableHandleValue aErrorOut) {
  std::string filename = aFetchInfo ? aFetchInfo->mBaseURL : "(unknown)";
  // ModuleResolveFailureNoWarn and ImportMapResolveInvalidBareSpecifierWarnRelative
  std::string text = aError == ResolveError::InvalidBareSpecifier
                         ? "The specifier \xe2\x80\x9c" + aSpecifier +
                               "\xe2\x80\x9d was a bare specifier, but was not remapped to anything. Relative module "
                               "specifiers must start with \xe2\x80\x9c./\xe2\x80\x9d, \xe2\x80\x9c../\xe2\x80\x9d or "
                               "\xe2\x80\x9c/\xe2\x80\x9d."
                         : "Error resolving module specifier \xe2\x80\x9c" + aSpecifier + "\xe2\x80\x9d.";
  JS::RootedValue file(cx), message(cx);
  bool ok = NewString(cx, filename.data(), filename.size(), &file) && NewString(cx, text.data(), text.size(), &message);
  JS::RootedString fileString(cx, ok ? file.toString() : nullptr), messageString(cx, ok ? message.toString() : nullptr);
  if (!ok || !JS::CreateError(cx, JSEXN_TYPEERR, nullptr, fileString, aLineNumber, aColumnNumber, nullptr,
                              messageString, JS::NothingHandleValue, aErrorOut)) {
    JS_ClearPendingException(cx);
    aErrorOut.setUndefined();
  }
}

// ScriptLoader::ReportErrorToConsole for a module whose fetch failed (ModuleSourceLoadFailed).
static void ReportModuleFetchFailure(const std::string& aURI) {
  tJs->modules.mFetchFailures++;
  std::string line = "Loading failed for the module with source \xe2\x80\x9c" + aURI + "\xe2\x80\x9d.";
  mrt_console(tJs->host, line.data(), line.size());
}

// The load of one graph: the modules that fail in it are failed for all of it, and forgotten after it.
// In Gecko the requests that wait for one fetch share its failure, and a later one fetches again
// (SetModuleFetchFinishedAndGetWaitingRequests).
//
// `aFailures`: [[url, type], ...], those that failed when bridge.js loaded the graph beforehand
// (loadModuleGraph); undefined when there are none.
class MOZ_RAII FailedModulesScope {
 public:
  FailedModulesScope() { std::swap(mOuter, tJs->modules.mFailedModules); }
  ~FailedModulesScope() { std::swap(mOuter, tJs->modules.mFailedModules); }
  bool Init(JSContext* cx, JS::HandleValue aFailures) {
    if (!aFailures.isObject()) return true;
    JS::RootedObject list(cx, &aFailures.toObject()), pair(cx);
    JS::RootedValue item(cx), url(cx), type(cx);
    uint32_t length = 0;
    if (!JS::GetArrayLength(cx, list, &length)) return false;
    for (uint32_t i = 0; i < length; i++) {
      if (!JS_GetElement(cx, list, i, &item) || !item.isObject()) return false;
      pair = &item.toObject();
      std::string uri, kind;
      if (!JS_GetElement(cx, pair, 0, &url) || !JS_GetElement(cx, pair, 1, &type) || !ArgUTF8(cx, url, uri) ||
          !ArgUTF8(cx, type, kind)) {
        return false;
      }
      tJs->modules.mFailedModules.insert(ModuleMapKey(cx, uri, kind == "json" ? JS::ModuleType::JSON : JS::ModuleType::JavaScript));
    }
    return true;
  }

 private:
  std::unordered_set<std::string> mOuter;
};

// The module's source text: __mrt.fetchModule(url, type, withCredentials) gives {url, text} (the final URL after
// redirects), or null when the fetch failed, the status was not 2xx or the MIME type is not the
// module type's (MimeTypeMatchesExpectedModuleType). Gecko's StartFetch through OnStreamComplete,
// which reports every failed fetch on the console.
static bool FetchModuleSource(JSContext* cx, ModuleLoadRequest* aRequest, std::string& aBaseURL,
                              JS::MutableHandleString aText) {
  if (tJs->modules.mRestoring) {
    tJs->modules.mRestoreFetched = true;
    return false;
  }
  tJs->modules.mFetches++;
  JS::RootedValueArray<3> args(cx);
  JS::RootedValue rval(cx);
  if (!NewString(cx, aRequest->mURI.data(), aRequest->mURI.size(), args[0])) return false;
  JSString* type = JS_NewStringCopyZ(cx, aRequest->mModuleType == JS::ModuleType::JSON ? "json" : "javascript");
  if (!type) return false;
  args[1].setString(type);
  args[2].setBoolean(aRequest->mWithCredentials);
  if (!CallMrtHook(cx, "fetchModule", args, &rval) || !rval.isObject()) {
    JS_ClearPendingException(cx);
    ReportModuleFetchFailure(aRequest->mURI);
    return false;
  }
  JS::RootedObject result(cx, &rval.toObject());
  JS::RootedValue url(cx), text(cx);
  if (!JS_GetProperty(cx, result, "url", &url) || !JS_GetProperty(cx, result, "text", &text) || !text.isString() ||
      !ArgUTF8(cx, url, aBaseURL)) {
    JS_ClearPendingException(cx);
    ReportModuleFetchFailure(aRequest->mURI);
    return false;
  }
  aText.set(text.toString());
  return true;
}

// CreateModuleScript: compiles the source as a module (JSON for a JSON module); a compile error
// becomes the module script's parse error. The record's private is the fetch info.
static ModuleScript* CreateModuleScript(JSContext* cx, std::unique_ptr<ModuleScript>& aOut, JS::HandleString aText,
                                        const std::string& aBaseURL, const std::string& aFilename,
                                        JS::ModuleType aType, bool aWithCredentials) {
  aOut = std::make_unique<ModuleScript>();
  ModuleScript* ms = aOut.get();
  ms->mFetchInfo->mBaseURL = aBaseURL;
  ms->mFetchInfo->mWithCredentials = aWithCredentials;
  JS::CompileOptions options(cx);
  options.setFileAndLine(aFilename.c_str(), 1).setNoScriptRval(true).setIntroductionType("srcScript");
  JS::RootedObject module(cx);
  {
    JS::AutoStableStringChars chars(cx);
    JS::SourceText<char16_t> source;
    if (chars.initTwoByte(cx, aText) &&
        source.init(cx, chars.twoByteChars(), JS_GetStringLength(aText), JS::SourceOwnership::Borrowed)) {
      module = aType == JS::ModuleType::JSON ? JS::CompileJsonModule(cx, options, source)
                                             : JS::CompileModule(cx, options, source);
    }
  }
  if (!module) {
    JS::RootedValue error(cx);
    if (!JS_GetPendingException(cx, &error) || error.isUndefined()) {
      JS_ClearPendingException(cx);
      aOut.reset();
      return nullptr;
    }
    JS_ClearPendingException(cx);
    ms->mParseError = error;
    return ms;
  }
  ms->mModuleRecord = module;
  if (!tJs->checkpointWindowScript.empty() && aType == JS::ModuleType::JavaScript) ms->mSource = aText;
  // a JSON module is a synthetic module: no script, no private
  if (JS::IsCyclicModule(module)) JS::SetModulePrivate(module, JS::PrivateValue(ms->mFetchInfo.get()));
  return ms;
}

static bool OnLoadRequestedModulesResolved(JSContext* cx, JS::HandleValue aHostDefined);
static bool OnLoadRequestedModulesRejected(JSContext* cx, JS::HandleValue aHostDefined, JS::HandleValue aError);

static void StartModuleLoad(JSContext* cx, ModuleLoadRequest* aRequest);
static bool FinishStaticImport(JSContext* cx, ModuleLoadRequest* aRequest, JS::HandleScript aReferrer,
                               JS::HandleObject aModuleRequest, JS::HandleValue aPayload);

// The fetches of `group` (imports asked for together, by one module) announced to
// __mrt.prefetchModules, which starts them at once in the HTTP viewer; those of modules already
// in the map, or failed in this graph, are left out. A failed or missing hook only loses the head start.
static void PrefetchImportGroup(JSContext* cx, const std::vector<std::unique_ptr<PendingImport>>& aGroup) {
  ModuleLoader& loader = tJs->modules;
  JS::RootedObject list(cx, JS::NewArrayObject(cx, 0));
  uint32_t n = 0;
  for (auto& p : aGroup) {
    if (!list) break;
    std::string key = ModuleMapKey(cx, p->mURI, p->mModuleType);
    if (loader.mFetchedModules.count(key) || loader.mFailedModules.count(key)) continue;
    JS::RootedValue url(cx), type(cx);
    if (!NewString(cx, p->mURI.data(), p->mURI.size(), &url)) break;
    JSString* t = JS_NewStringCopyZ(cx, p->mModuleType == JS::ModuleType::JSON ? "json" : "javascript");
    if (!t) break;
    type.setString(t);
    JS::RootedValue withCredentials(cx, JS::BooleanValue(p->mWithCredentials));
    JS::RootedObject entry(cx, JS::NewArrayObject(cx, 0));
    if (!entry || !JS_SetElement(cx, entry, 0, url) || !JS_SetElement(cx, entry, 1, type) ||
        !JS_SetElement(cx, entry, 2, withCredentials) || !JS_SetElement(cx, list, n++, entry)) {
      break;
    }
  }
  JS::RootedValue rval(cx);
  if (list && n > 1) {
    JS::RootedValueArray<1> args(cx);
    args[0].setObject(*list);
    CallMrtHook(cx, "prefetchModules", args, &rval);
  }
  JS_ClearPendingException(cx);
}

// Loads the static imports one module asked for (queued by HostLoadImportedModule) and, depth
// first, everything below each before the next: the order the imports completed in when each was
// fetched inside HostLoadImportedModule, so the graph's first error is the same one (WPT
// choice-of-error-1: the parse error each root reports). The group's fetches are started together
// first (PrefetchImportGroup), as Gecko fetches a module's imports in parallel; each used to wait
// for the one before it, and Yahoo Finance's quote route imports about 100 modules, 15-25 ms each
// from the network (task 79471).
static void LoadImportGroup(JSContext* cx, std::vector<std::unique_ptr<PendingImport>> aGroup) {
  ModuleLoader& loader = tJs->modules;
  PrefetchImportGroup(cx, aGroup);
  for (auto& p : aGroup) {
    ModuleLoadRequest request{ModuleLoadRequest::Kind::StaticImport, p->mURI, p->mModuleType, p->mWithCredentials};
    StartModuleLoad(cx, &request);
    JS::RootedScript referrer(cx, p->mReferrer);
    JS::RootedObject moduleRequest(cx, p->mModuleRequest);
    JS::RootedValue payload(cx, p->mPayload);
    if (!FinishStaticImport(cx, &request, referrer, moduleRequest, payload) && JS_IsExceptionPending(cx)) {
      JS::FinishLoadingImportedModuleFailedWithPendingException(cx, payload);
    }
    // (the imports of the module just handed to the engine)
    std::vector<std::unique_ptr<PendingImport>> children = std::move(loader.mPendingImports);
    loader.mPendingImports.clear();
    if (!children.empty()) LoadImportGroup(cx, std::move(children));
  }
}

// StartFetchingModuleDependencies: loads the graph below a top-level module or a dynamic import's
// module. Every fetch completes before this returns, so the graph is loaded (or failed) by then.
static void StartFetchingModuleDependencies(JSContext* cx, ModuleLoadRequest* aRequest) {
  JS::RootedObject module(cx, aRequest->mModuleScript->mModuleRecord);
  JS::RootedValue hostDefined(cx, JS::PrivateValue(aRequest));
  tJs->modules.mLoadingGraphs++;
  if (!JS::LoadRequestedModules(cx, module, hostDefined, OnLoadRequestedModulesResolved,
                                OnLoadRequestedModulesRejected)) {
    JS::RootedValue error(cx);
    if (!JS_GetPendingException(cx, &error)) error.setUndefined();
    JS_ClearPendingException(cx);
    OnLoadRequestedModulesRejected(cx, hostDefined, error);
  }
  // (after a failure the engine ignores the rest of the graph's loads: ContinueModuleLoading)
  std::vector<std::unique_ptr<PendingImport>> imports = std::move(tJs->modules.mPendingImports);
  tJs->modules.mPendingImports.clear();
  if (!imports.empty()) LoadImportGroup(cx, std::move(imports));
  tJs->modules.mLoadingGraphs--;
  // the dynamic import's error, if any, stays pending for DynamicImportTask; a top-level one is in
  // the module script
}

static bool OnLoadRequestedModulesResolved(JSContext* cx, JS::HandleValue aHostDefined) {
  // the request is ready (SetReady, LoadFinished); its caller goes on from there
  return true;
}

static bool OnLoadRequestedModulesRejected(JSContext* cx, JS::HandleValue aHostDefined, JS::HandleValue aError) {
  auto* request = static_cast<ModuleLoadRequest*>(aHostDefined.toPrivate());
  ModuleScript* moduleScript = request->mModuleScript;
  if (request->IsDynamicImport()) {
    // the import's promise is rejected by DynamicImportTask with this error, left pending for it
    // (as the shell's loader does), or with Gecko's TypeError when there is none
    if (!aError.isUndefined()) JS_SetPendingException(cx, aError);
  } else if (moduleScript && !aError.isUndefined()) {
    // Step 7.1. If state.[[ErrorToRethrow]] is not null, set moduleScript's error to rethrow
    moduleScript->mErrorToRethrow = aError;
  } else {
    // Step 7.2. Otherwise, run onComplete given null.
    request->mModuleScript = nullptr;
  }
  request->mErrored = true;
  return true;
}

// StartModuleLoad, through OnFetchComplete: a module in the map is used as it is (WaitForModuleFetch,
// then ResumeWaitingRequest), but one that failed in this graph stays failed; otherwise it is fetched
// and compiled and put in the map. Afterwards mModuleScript is null when the fetch failed.
static void StartModuleLoad(JSContext* cx, ModuleLoadRequest* aRequest) {
  ModuleLoader& loader = tJs->modules;
  std::string key = ModuleMapKey(cx, aRequest->mURI, aRequest->mModuleType);
  // (failed first: a script that started later may have loaded it since)
  bool failed = loader.mFailedModules.count(key);
  auto it = loader.mFetchedModules.find(key);
  if (!failed && it == loader.mFetchedModules.end()) {
    std::string baseURL;
    JS::RootedString text(cx);
    std::unique_ptr<ModuleScript> ms;
    if (FetchModuleSource(cx, aRequest, baseURL, &text)) {
      CreateModuleScript(cx, ms, text, baseURL, aRequest->mURI, aRequest->mModuleType, aRequest->mWithCredentials);
    }
    // SetModuleFetchFinishedAndGetWaitingRequests: only a module that loaded goes into the map
    failed = !ms;
    if (failed) loader.mFailedModules.insert(key);
    else it = loader.mFetchedModules.emplace(key, std::move(ms)).first;
  }
  aRequest->mModuleScript = failed ? nullptr : it->second.get();
  if (!aRequest->mModuleScript || aRequest->mModuleScript->HasParseError()) aRequest->mErrored = true;
}

// OnFetchSucceeded and OnFetchFailed for a static import: completes the importing module's request
// for it (FinishLoadingImportedModule), with the module or with the error.
static bool FinishStaticImport(JSContext* cx, ModuleLoadRequest* aRequest, JS::HandleScript aReferrer,
                               JS::HandleObject aModuleRequest, JS::HandleValue aPayload) {
  ModuleScript* ms = aRequest->mModuleScript;
  if (!ms) {
    // Step 14.2: a null module script; the TypeError is not made, as nothing reads it for a
    // static import (OnFetchFailed)
    return JS::FinishLoadingImportedModuleFailed(cx, aPayload, JS::UndefinedHandleValue);
  }
  if (ms->HasParseError()) {
    JS::RootedValue parseError(cx, ms->mParseError);
    return JS::FinishLoadingImportedModuleFailed(cx, aPayload, parseError);
  }
  JS::RootedObject module(cx, ms->mModuleRecord);
  return JS::FinishLoadingImportedModule(cx, aReferrer, aModuleRequest, aPayload, module, false);
}

static bool DynamicImportTask(JSContext* cx, unsigned argc, JS::Value* vp);

// ModuleLoaderBase::HostLoadImportedModule (https://html.spec.whatwg.org/#hostloadimportedmodule).
static bool HostLoadImportedModule(JSContext* cx, JS::HandleScript aReferrer, JS::HandleObject aModuleRequest,
                                   JS::HandleValue aHostDefined, JS::HandleValue aPayload, uint32_t aLineNumber,
                                   JS::ColumnNumberOneOrigin aColumnNumber) {
  JS::RootedObject payloadObject(cx, aPayload.isObject() ? &aPayload.toObject() : nullptr);
  bool isDynamicImport = payloadObject && JS::IsPromiseObject(payloadObject);
  JS::RootedString specifierString(cx, JS::GetModuleRequestSpecifier(cx, aModuleRequest));
  std::string specifier;
  JS::RootedValue spec(cx, JS::StringValue(specifierString));
  if (!specifierString || !ArgUTF8(cx, spec, specifier)) return false;

  // (held: what runs below may collect the script)
  RefPtr<ScriptFetchInfo> fetchInfo = GetScriptFetchInfoOrNull(cx, aReferrer);
  std::string baseURL = fetchInfo ? fetchInfo->mBaseURL : DocumentBaseURL(cx);
  // (the importer's fetch options are the import's)
  bool withCredentials = fetchInfo && fetchInfo->mWithCredentials;
  std::string url;
  ResolveError error = ResolveModuleSpecifier(cx, baseURL, specifier, url);
  // Step 9. If the previous step threw an exception: FinishLoadingImportedModule with it
  if (error != ResolveError::None) {
    JS::RootedValue errorValue(cx);
    HandleResolveFailure(cx, fetchInfo, specifier, error, aLineNumber, aColumnNumber, &errorValue);
    JS::FinishLoadingImportedModuleFailed(cx, aPayload, errorValue);
    return true;
  }

  JS::ModuleType moduleType = JS::GetModuleRequestType(cx, aModuleRequest);
  // IsModuleTypeAllowed; CSS modules are behind a pref in Firefox and not built here
  if (moduleType != JS::ModuleType::JavaScript && moduleType != JS::ModuleType::JSON) {
    std::string text = url + ": invalid module type";
    std::string filename = fetchInfo ? fetchInfo->mBaseURL : "(unknown)";
    JS::RootedValue file(cx), message(cx), errorValue(cx);
    bool ok = NewString(cx, filename.data(), filename.size(), &file) && NewString(cx, text.data(), text.size(), &message);
    JS::RootedString fileString(cx, ok ? file.toString() : nullptr), messageString(cx, ok ? message.toString() : nullptr);
    if (ok && JS::CreateError(cx, JSEXN_TYPEERR, nullptr, fileString, 0, JS::ColumnNumberOneOrigin(), nullptr,
                              messageString, JS::NothingHandleValue, &errorValue)) {
      JS_SetPendingException(cx, errorValue);
    }
    return false;
  }

  if (isDynamicImport) {
    // the rest of the load is a task of its own (Gecko's fetch completes from the network), which
    // __mrt.startImport(url, type, task, closure, withCredentials) queues or runs once the graph's
    // modules are fetched
    // (no referrer: it only records the module on an importing module, which the module map does
    // here too; the shell's loader passes none either)
    // (`failures`: startImport puts the modules in it that did not load)
    JS::RootedObject closure(cx, JS_NewPlainObject(cx)), failures(cx, JS::NewArrayObject(cx, 0));
    JS::RootedValue request(cx, JS::ObjectValue(*aModuleRequest)), urlValue(cx);
    JS::RootedValue credentialsValue(cx, JS::BooleanValue(withCredentials));
    if (!closure || !failures || !NewString(cx, url.data(), url.size(), &urlValue) ||
        !JS_DefineProperty(cx, closure, "failures", failures, 0) ||
        !JS_DefineProperty(cx, closure, "moduleRequest", request, 0) ||
        !JS_DefineProperty(cx, closure, "payload", aPayload, 0) || !JS_DefineProperty(cx, closure, "url", urlValue, 0) ||
        !JS_DefineProperty(cx, closure, "withCredentials", credentialsValue, 0)) {
      return false;
    }
    JSFunction* fun = JS_NewFunction(cx, DynamicImportTask, 1, 0, "DynamicImportTask");
    if (!fun) return false;
    JS::RootedValueArray<5> args(cx);
    args[0].set(urlValue);
    args[4].set(credentialsValue);
    args[2].setObject(*JS_GetFunctionObject(fun));
    args[3].setObject(*closure);
    JSString* type = JS_NewStringCopyZ(cx, moduleType == JS::ModuleType::JSON ? "json" : "javascript");
    if (!type) return false;
    args[1].setString(type);
    JS::RootedValue rval(cx);
    if (!CallMrtHook(cx, "startImport", args, &rval)) {
      JS_ReportErrorNumberASCII(cx, js::GetErrorMessage, nullptr, JSMSG_DYNAMIC_IMPORT_FAILED, url.c_str());
      return false;
    }
    return true;
  }

  // inside a graph's load: loaded with the other imports of its module (LoadImportGroup)
  if (tJs->modules.mLoadingGraphs > 0) {
    tJs->modules.mPendingImports.push_back(
        std::make_unique<PendingImport>(cx, aReferrer, aModuleRequest, aPayload, url, moduleType, withCredentials));
    return true;
  }
  ModuleLoadRequest request{ModuleLoadRequest::Kind::StaticImport, url, moduleType, withCredentials};
  StartModuleLoad(cx, &request);
  return FinishStaticImport(cx, &request, aReferrer, aModuleRequest, aPayload);
}

// The task of a dynamic import: StartModuleLoad, StartFetchingModuleDependencies (OnFetchSucceeded
// for a dynamic import), then ProcessDynamicImport, which hands the module to the engine to link and
// evaluate in a promise job (usePromise, as Gecko's script loader); or the import's promise is
// rejected (OnFetchFailed, OnLoadRequestedModulesRejected).
static bool DynamicImportTask(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  // (a blocked window's import is neither fetched nor run: BlockScripts)
  if (ScriptsBlocked(JS::CurrentGlobalOrNull(cx))) {
    args.rval().setUndefined();
    return true;
  }
  args.rval().setUndefined();
  if (!args.get(0).isObject()) return true;
  JS::RootedObject closure(cx, &args[0].toObject());
  // (`cancelled`: a navigation of the frame ended the load. Nothing goes into the module map, which
  // other windows use too)
  bool cancelled = JS::ToBoolean(args.get(1));
  JS::RootedValue requestValue(cx), payload(cx), urlValue(cx), credentialsValue(cx);
  std::string url;
  JS::RootedValue failures(cx);
  FailedModulesScope failed;
  if (!JS_GetProperty(cx, closure, "moduleRequest", &requestValue) || !JS_GetProperty(cx, closure, "payload", &payload) ||
      !JS_GetProperty(cx, closure, "url", &urlValue) || !ArgUTF8(cx, urlValue, url) ||
      !JS_GetProperty(cx, closure, "withCredentials", &credentialsValue) ||
      !JS_GetProperty(cx, closure, "failures", &failures) || !failed.Init(cx, failures)) {
    return false;
  }
  JS::RootedObject moduleRequest(cx, &requestValue.toObject());
  ModuleLoadRequest request{ModuleLoadRequest::Kind::DynamicImport, url,
                            JS::GetModuleRequestType(cx, moduleRequest), JS::ToBoolean(credentialsValue)};
  if (!cancelled) StartModuleLoad(cx, &request);
  ModuleScript* ms = request.mModuleScript;
  if (ms && ms->HasParseError()) {
    JS::RootedValue parseError(cx, ms->mParseError);
    return JS::FinishLoadingImportedModuleFailed(cx, payload, parseError);
  }
  JS::RootedValue loadError(cx);
  if (ms) {
    StartFetchingModuleDependencies(cx, &request);
    if (request.mErrored && JS_IsExceptionPending(cx)) {
      JS_GetPendingException(cx, &loadError);
      JS_ClearPendingException(cx);
    }
  }
  if (!ms || request.mErrored) {
    if (!loadError.isUndefined()) return JS::FinishLoadingImportedModuleFailed(cx, payload, loadError);
    JS_ReportErrorNumberASCII(cx, js::GetErrorMessage, nullptr, JSMSG_DYNAMIC_IMPORT_FAILED, url.c_str());
    return JS::FinishLoadingImportedModuleFailedWithPendingException(cx, payload);
  }
  // ProcessDynamicImport, then FinishLoadingImportedModule
  JS::RootedObject module(cx, ms->mModuleRecord);
  return JS::FinishLoadingImportedModule(cx, nullptr, moduleRequest, payload, module, true);
}

// import.meta.resolve (ModuleLoaderBase::ImportMetaResolve): the specifier resolved against the
// module's base URL; the module record is in the function's reserved slot.
static bool ImportMetaResolve(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject moduleRecord(cx, &js::GetFunctionNativeReserved(&args.callee(), 0).toObject());
  auto* fetchInfo = static_cast<ScriptFetchInfo*>(JS::GetModulePrivate(moduleRecord).toPrivate());
  std::string specifier, url;
  if (!ArgUTF8(cx, args.get(0), specifier)) return false;
  ResolveError error = ResolveModuleSpecifier(cx, fetchInfo->mBaseURL, specifier, url);
  if (error != ResolveError::None) {
    JS::RootedValue errorValue(cx);
    HandleResolveFailure(cx, fetchInfo, specifier, error, 0, JS::ColumnNumberOneOrigin(), &errorValue);
    JS_SetPendingException(cx, errorValue);
    return false;
  }
  return NewString(cx, url.data(), url.size(), args.rval());
}

// HostPopulateImportMeta: import.meta.url, the module's base URL, and import.meta.resolve.
static bool HostPopulateImportMeta(JSContext* cx, JS::HandleObject aModuleRecord, JS::HandleObject aMetaObject) {
  auto* fetchInfo = static_cast<ScriptFetchInfo*>(JS::GetModulePrivate(aModuleRecord).toPrivate());
  JS::RootedValue url(cx);
  if (!NewString(cx, fetchInfo->mBaseURL.data(), fetchInfo->mBaseURL.size(), &url) ||
      !JS_DefineProperty(cx, aMetaObject, "url", url, JSPROP_ENUMERATE)) {
    return false;
  }
  JSFunction* resolveFunc = js::DefineFunctionWithReserved(cx, aMetaObject, "resolve", ImportMetaResolve, 1,
                                                           JSPROP_ENUMERATE);
  if (!resolveFunc) return false;
  js::SetFunctionNativeReserved(JS_GetFunctionObject(resolveFunc), 0, JS::ObjectValue(*aModuleRecord));
  return true;
}

// An exception the engine reports by itself: a module whose evaluation threw (OnRootModuleRejected)
// or an uncatchable job. Gecko's preparer reports it through an AutoEntryScript: at the current
// window (ReportExceptionAt), or in a worker through the worker's error report (bridge.js: an
// ErrorEvent at its global, then its parent).
static void ReportModuleException(JSContext* cx) {
  JS::RootedValue exn(cx);
  if (!JS_GetPendingException(cx, &exn)) {
    JS_ClearPendingException(cx);
    return;
  }
  JS_ClearPendingException(cx);
  // (Gecko's report of a module's error has no place for a thrown value that is not an Error)
  if (!tJs->worker) return ReportExceptionAt(cx, nullptr, exn, nullptr, "uncaught exception in a module script:", true);
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  JS::RootedValue mrt(cx), fn(cx), rval(cx);
  if (global && JS_GetProperty(cx, global, "__mrt", &mrt) && mrt.isObject()) {
    JS::RootedObject mrtObj(cx, &mrt.toObject());
    if (JS_GetProperty(cx, mrtObj, "workerError", &fn) && fn.isObject() &&
        JS_CallFunctionValue(cx, mrtObj, fn, JS::HandleValueArray(exn), &rval)) {
      return;
    }
  }
  JS_ClearPendingException(cx);
  ConsoleReport(cx, "uncaught exception in a module script:", exn);
}

// CycleCollectedJSRuntime::EnvironmentPreparer
struct EnvironmentPreparer final : js::ScriptEnvironmentPreparer {
  void invoke(JS::HandleObject global, Closure& closure) override {
    JSContext* cx = tJs->cx;
    JSAutoRealm ar(cx, global);
    if (!closure(cx) && JS_IsExceptionPending(cx)) ReportModuleException(cx);
  }
};
static EnvironmentPreparer sEnvironmentPreparer;

// __mrtModuleScript(url, text, withCredentials[, failures]): a <script type=module>'s module graph
// fetched, linked and evaluated, as ScriptLoader and ModuleLoaderBase do for a top-level module request.
// `text` null: an external script at `url`; otherwise an inline one whose base URL is `url`.
// `withCredentials`: whether its crossorigin is use-credentials, for its fetch and its imports'.
// `failures`: the modules that already failed to load for this script (FailedModulesScope). Returns 0
// when evaluated, 1 when
// the script or a module of its graph could not be fetched (the element's error event), 2 when it
// threw while compiling, linking or evaluating (reported on the console). In a module worker (no
// element; `text` null) a graph that did not compile or link returns 3 with nothing reported, and an
// evaluation error is reported through the worker's error report (ReportModuleException).
NATIVE(Global_mrtModuleScript) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  std::string url;
  if (!ArgUTF8(cx, args.get(0), url)) return false;
  ModuleLoadRequest request{ModuleLoadRequest::Kind::TopLevel, url, JS::ModuleType::JavaScript,
                            JS::ToBoolean(args.get(2))};
  ModuleLoader& loader = tJs->modules;
  if (args.get(1).isString()) {
    JS::RootedString text(cx, args[1].toString());
    std::unique_ptr<ModuleScript> ms;
    request.mModuleScript = CreateModuleScript(cx, ms, text, url, url, JS::ModuleType::JavaScript, request.mWithCredentials);
    if (ms) loader.mInline.push_back(std::move(ms));
    if (!request.mModuleScript || request.mModuleScript->HasParseError()) request.mErrored = true;
  }
  {
    FailedModulesScope failed;
    if (!failed.Init(cx, args.get(3))) return false;
    if (!args.get(1).isString()) StartModuleLoad(cx, &request);
    ModuleScript* loaded = request.mModuleScript;
    if (loaded && loaded->HasParseError()) {
      // OnFetchFailed for a top-level request: the parse error is the error to rethrow
      loaded->mErrorToRethrow = loaded->mParseError;
    } else if (loaded && !loaded->HasErrorToRethrow()) {
      StartFetchingModuleDependencies(cx, &request);
    }
  }
  ModuleScript* ms = request.mModuleScript;
  if (!ms) {
    // the error event (the failed fetch was reported on the console)
    args.rval().setInt32(1);
    return true;
  }
  // InstantiateModuleGraph
  JS::RootedObject module(cx, ms->mModuleRecord);
  if (!ms->HasErrorToRethrow() && !JS::ModuleLink(cx, module)) {
    JS::RootedValue exception(cx);
    if (JS_GetPendingException(cx, &exception)) ms->mErrorToRethrow = exception;
    JS_ClearPendingException(cx);
  }
  // EvaluateModule
  if (ms->HasErrorToRethrow()) {
    // a module worker's graph that did not parse, load or link fails the worker's load (a plain error
    // event at the Worker, WorkerScriptLoader), with nothing reported
    if (tJs->worker) {
      args.rval().setInt32(3);
      return true;
    }
    JS::RootedValue error(cx, ms->mErrorToRethrow);
    JS_SetPendingException(cx, error);
    ReportModuleException(cx);
    args.rval().setInt32(2);
    return true;
  }
  JS::RootedValue rval(cx);
  bool ok = JS::ModuleEvaluate(cx, module, &rval);
  JS::RootedObject evaluationPromise(cx, rval.isObject() ? &rval.toObject() : nullptr);
  if (!ok) {
    ReportModuleException(cx);
    args.rval().setInt32(2);
    return true;
  }
  bool threw = evaluationPromise && JS::GetPromiseState(evaluationPromise) == JS::PromiseState::Rejected;
  // the rejection is reported by the engine (OnRootModuleRejected, through the preparer)
  if (!JS::ThrowOnModuleEvaluationFailure(cx, evaluationPromise, JS::ReportModuleErrorsAsync)) {
    ReportModuleException(cx);
  }
  args.rval().setInt32(threw ? 2 : 0);
  return true;
}

// __mrtClassicScript(text, url, line, column[, callerURL, callerLine[, report[, value[, baseURL, withCredentials]]]]): a window's classic script
// compiled and run in this global, as ScriptLoader's FillCompileOptionsForRequest and EvaluateScript
// do: named `url` (the script's own for an external one, the document's for an inline one) from
// `line`, and from `column` (one-based) when it is not 0, which is a parser-made inline script's. An
// inline script that page script inserted names its caller's place too, as
// setIntroductionInfoToCaller's "injectedScript" does: "<callerURL> line <callerLine> >
// injectedScript". Its errors and stacks name that place, and its top-level declarations are the
// global's, shared with the other scripts. What it throws, a SyntaxError included, is thrown; with
// `report`, a string, it is instead reported at this window led by `report` on the console
// (ReportPendingException, with the place it was thrown, as ScriptLoader's AutoEntryScript reports
// it), and the result is whether it threw. With `value` (an eighth argument, true) the result is
// the script's completion value instead, undefined when it threw (a javascript: URL's, nsJSThunk).
// `baseURL` and `withCredentials` (the ninth and tenth) are its ScriptFetchInfo, which its import()
// calls use; a script given no `baseURL` has none.
// In a blocked window (BlockScripts) nothing runs, and the result is as for a script that returned.
NATIVE(Global_mrtClassicScript) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (ScriptsBlocked(JS::CurrentGlobalOrNull(cx))) {
    if (args.get(6).isString() && !JS::ToBoolean(args.get(7))) args.rval().setBoolean(false);
    else args.rval().setUndefined();
    return true;
  }
  std::string url, callerURL;
  JS::RootedString text(cx, JS::ToString(cx, args.get(0)));
  if (!text || !ArgUTF8(cx, args.get(1), url)) return false;
  uint32_t line = 1, column = 0, callerLine = 0;
  if (!JS::ToUint32(cx, args.get(2), &line) || !JS::ToUint32(cx, args.get(3), &column)) return false;
  bool introduced = args.get(4).isString();
  if (introduced && (!ArgUTF8(cx, args.get(4), callerURL) || !JS::ToUint32(cx, args.get(5), &callerLine))) return false;
  bool wantValue = JS::ToBoolean(args.get(7));
  JS::CompileOptions options(cx);
  options.setFileAndLine(url.c_str(), line ? line : 1).setNoScriptRval(!wantValue).setIsRunOnce(true);
  if (column) options.setColumn(JS::ColumnNumberOneOrigin(column));
  if (introduced) options.setIntroductionInfo(callerURL.c_str(), "injectedScript", callerLine, 0);
  JS::AutoStableStringChars chars(cx);
  JS::SourceText<char16_t> source;
  if (!chars.initTwoByte(cx, text) ||
      !source.init(cx, chars.twoByteChars(), JS_GetStringLength(text), JS::SourceOwnership::Borrowed)) {
    return false;
  }
  RefPtr<ScriptFetchInfo> fetchInfo;
  if (args.get(8).isString()) {
    std::string baseURL;
    if (!ArgUTF8(cx, args.get(8), baseURL)) return false;
    fetchInfo = new ScriptFetchInfo(std::move(baseURL), JS::ToBoolean(args.get(9)));
  }
  JS::RootedValue rval(cx);
  JS::RootedScript script(cx, JS::Compile(cx, options, source));
  if (script && fetchInfo) JS::SetScriptPrivate(script, JS::PrivateValue(fetchInfo.get()));
  bool ok = script && JS_ExecuteScript(cx, script, &rval);
  if (!args.get(6).isString()) {
    if (ok && wantValue) args.rval().set(rval);
    else args.rval().setUndefined();
    return ok;
  }
  if (!ok) {
    std::string what;
    JS::RootedValue lead(cx, args[6]);
    JS::ExceptionStack exnStack(cx);
    if (!JS::StealPendingExceptionStack(cx, &exnStack)) {  // (uncatchable)
      if (wantValue) args.rval().setUndefined();
      else args.rval().setBoolean(true);
      return StoppedScriptEndsHere(cx);
    }
    if (!ArgUTF8(cx, lead, what)) return false;
    JS::RootedValue exn(cx, exnStack.exception());
    JS::RootedObject stack(cx, exnStack.stack());
    ReportExceptionAt(cx, nullptr, exn, stack, what);
  }
  if (wantValue) args.rval().set(ok ? rval.get() : JS::UndefinedValue());
  else args.rval().setBoolean(!ok);
  return true;
}

// __mrtScriptsBlocked(): whether this window's page code is blocked (BlockScripts).
NATIVE(Global_mrtScriptsBlocked) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setBoolean(ScriptsBlocked(JS::CurrentGlobalOrNull(cx)));
  return true;
}

// __mrtScriptPosition(element): a parser-made <script>'s [line, column] in its document, once (the
// script runs once); null for one script made.
NATIVE(Global_mrtScriptPosition) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t id;
  if (!ArgNode(cx, args, 0, &id)) return false;
  uint64_t position = mrt_dom_take_script_position(tJs->host, id);
  if (!position) {
    args.rval().setNull();
    return true;
  }
  JS::RootedValueArray<2> values(cx);
  values[0].setNumber(uint32_t(position >> 32));
  values[1].setNumber(uint32_t(position));
  JSObject* array = JS::NewArrayObject(cx, values);
  if (!array) return false;
  args.rval().setObject(*array);
  return true;
}

static bool IgnoreLoadRequestedModules(JSContext* cx, JS::HandleValue aHostDefined) { return true; }
static bool IgnoreLoadRequestedModulesError(JSContext* cx, JS::HandleValue aHostDefined, JS::HandleValue aError) {
  return true;
}

// __mrtModuleImports(url, type, text, fetch, withCredentials): one module made ready for a graph that bridge.js loads
// without blocking (loadModuleGraph), and the static imports below it that are not loaded yet, as
// [[url, type, withCredentials], ...]. `text` null: the module at `url`, fetched (__mrt.fetchModule) and put in the
// module map if it is not there; with `fetch` false one that is not there gives null. `text` a string:
// an inline script with base URL `url`, compiled only to read its imports. A module that did not load
// gives false, for bridge.js to keep: the map does not. One that did not compile, or has an import
// that does not resolve, gives the imports found before the error:
// __mrtModuleScript meets the error again and reports it.
NATIVE(Global_mrtModuleImports) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  ModuleLoader& loader = tJs->modules;
  std::string url, type;
  if (!ArgUTF8(cx, args.get(0), url) || !ArgUTF8(cx, args.get(1), type)) return false;
  JS::ModuleType moduleType = type == "json" ? JS::ModuleType::JSON : JS::ModuleType::JavaScript;
  bool withCredentials = JS::ToBoolean(args.get(4));
  std::unique_ptr<ModuleScript> inlineScript;
  ModuleScript* ms;
  if (args.get(2).isString()) {
    JS::RootedString text(cx, args[2].toString());
    ms = CreateModuleScript(cx, inlineScript, text, url, url, moduleType, withCredentials);
  } else {
    if (!JS::ToBoolean(args.get(3)) && !loader.mFetchedModules.count(ModuleMapKey(cx, url, moduleType))) {
      args.rval().setNull();
      return true;
    }
    ModuleLoadRequest request{ModuleLoadRequest::Kind::StaticImport, url, moduleType, withCredentials};
    FailedModulesScope failed;
    StartModuleLoad(cx, &request);
    ms = request.mModuleScript;
    if (!ms) {
      args.rval().setBoolean(false);
      return true;
    }
  }
  std::vector<std::unique_ptr<PendingImport>> imports;
  JS::RootedObject module(cx, ms && !ms->HasParseError() ? ms->mModuleRecord.get() : nullptr);
  if (module && JS::IsCyclicModule(module)) {
    // The engine asks HostLoadImportedModule for each import that is missing. They are only listed:
    // this load is left unfinished, and the script's own load asks again and finds them in the map.
    std::vector<std::unique_ptr<PendingImport>> outer = std::move(loader.mPendingImports);
    loader.mPendingImports.clear();
    loader.mLoadingGraphs++;
    JS::RootedValue hostDefined(cx, JS::UndefinedValue());
    if (!JS::LoadRequestedModules(cx, module, hostDefined, IgnoreLoadRequestedModules, IgnoreLoadRequestedModulesError)) {
      JS_ClearPendingException(cx);
    }
    loader.mLoadingGraphs--;
    imports = std::move(loader.mPendingImports);
    loader.mPendingImports = std::move(outer);
  }
  // (the record outlives its fetch info, which its private points to)
  if (inlineScript && module) JS::SetModulePrivate(module, JS::UndefinedValue());
  JS::RootedObject list(cx, JS::NewArrayObject(cx, 0));
  if (!list) return false;
  for (uint32_t i = 0; i < imports.size(); i++) {
    JS::RootedValueArray<3> fields(cx);
    if (!NewString(cx, imports[i]->mURI.data(), imports[i]->mURI.size(), fields[0])) return false;
    JSString* t = JS_NewStringCopyZ(cx, imports[i]->mModuleType == JS::ModuleType::JSON ? "json" : "javascript");
    if (!t) return false;
    fields[1].setString(t);
    fields[2].setBoolean(imports[i]->mWithCredentials);
    JS::RootedObject entry(cx, JS::NewArrayObject(cx, fields));
    if (!entry || !JS_SetElement(cx, list, i, entry)) return false;
  }
  args.rval().setObject(*list);
  return true;
}

// __mrtModuleStats(): [fetches, failed fetches, modules in the map] for the report.
NATIVE(Global_mrtModuleStats) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  ModuleLoader& loader = tJs->modules;
  JS::RootedValueArray<3> values(cx);
  values[0].setNumber(double(loader.mFetches));
  values[1].setNumber(double(loader.mFetchFailures));
  values[2].setNumber(double(loader.mFetchedModules.size() + loader.mInline.size()));
  JSObject* array = JS::NewArrayObject(cx, values);
  if (!array) return false;
  args.rval().setObject(*array);
  return true;
}

static bool Illegal_constructor(JSContext* cx, unsigned argc, JS::Value* vp) {
  ThrowTypeError(cx, "Illegal constructor.");
  return false;
}

static bool SVGElement_constructor(JSContext* cx, unsigned argc, JS::Value* vp) {
  return ThrowTypeError(cx, "Illegal constructor.");
}

// A prototype in global slot `slot` whose own prototype is the one in `parent_slot` (or
// Object.prototype for -1), and a global constructor `name` for it, so that `instanceof` works.
// new EventTarget(): Gecko's ConstructibleEventTarget, an object with only EventTarget's members,
// whose prototype is new.target's (so classes can extend EventTarget). Its listeners are kept by
// the prelude's event code, as for any other target.
static const JSClass kEventTargetClass = {"EventTarget", 0};
static bool EventTarget_constructor(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!args.isConstructing()) {
    ThrowTypeError(cx, "EventTarget constructor: 'new' is required");
    return false;
  }
  JSObject* obj = JS_NewObjectForConstructor(cx, &kEventTargetClass, args);
  if (!obj) return false;
  args.rval().setObject(*obj);
  return true;
}

// ---- the receiver and argument checks of the C++ layer's node members (Web IDL
// #dfn-create-operation-function steps 2 and 5, #dfn-attribute-getter) ----
//
// A member Firefox writes in C++ checks that `this` implements the interface whose prototype holds
// it, then that it got its required arguments. Many of the natives here are shared by several
// interfaces (ParentNode's querySelector is on Document, DocumentFragment and Element; ShadowRoot's
// getElementById is Document's), and their own ThisNode checks only that `this` is a node. So the
// members of a node interface below Node are made as MemberTrampoline functions, one per interface
// prototype as Web IDL makes them: each holds its native, its interface's slot and its operation's
// required argument count (the spec's nargs, which is the IDL length: prelude.js's shapeInterface
// gives the same lengths from DOM_ARITY), checks both, then calls the native. A getter or setter
// checks only `this` (a setter called with no argument converts undefined).
enum { TRAMPOLINE_NATIVE, TRAMPOLINE_CHECK };
static const char* SlotInterface(int slot, int* aParent);
// the registry's interfaces (native_interfaces.h): their slot field is kNativeSlotBase + index
static const int kRegistrySlotBase = 0x1000;
static bool NativeImplements(JSContext* cx, int i, JS::HandleValue thisv, bool* yes);
static const char* NativeInterfaceName(int i);
// The name of the interface of a trampoline's slot field.
static const char* TrampolineInterface(int slot) {
  int parent;
  return slot >= kRegistrySlotBase ? NativeInterfaceName(slot - kRegistrySlotBase) : SlotInterface(slot, &parent);
}

// Whether node `id` implements the interface of prototype slot `slot`
static bool NodeImplementsSlot(uint32_t id, int slot) {
  for (int s = ProtoSlotOf(id), parent; s >= 0; s = parent) {
    if (s == slot) return true;
    SlotInterface(s, &parent);
  }
  return false;
}

static bool MemberTrampoline(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* callee = &args.callee();
  int32_t check = js::GetFunctionNativeReserved(callee, TRAMPOLINE_CHECK).toInt32();
  int slot = check & 0xffff, required = check >> 16;
  if (slot >= kRegistrySlotBase) {
    // a registry interface's member: the entry's own check, its TypeError in the member's realm
    bool yes;
    if (!NativeImplements(cx, slot - kRegistrySlotBase, args.thisv(), &yes)) return false;
    if (!yes) {
      JSAutoRealm ar(cx, callee);
      JS::RootedString fid(cx, JS_GetMaybePartialFunctionId(JS_GetObjectFunction(callee)));
      JS::UniqueChars member = fid ? JS_EncodeStringToUTF8(cx, fid) : nullptr;
      return ThrowTypeError(cx, "'%s' called on an object that does not implement interface %s.", member ? member.get() : "",
                            TrampolineInterface(slot));
    }
  } else if (slot != SLOT_NODE) {
    // (Node's own members: the native's ThisNode checks `this`)
    uint32_t id = NodeOf(args.thisv());
    if (!id || !NodeImplementsSlot(id, slot)) return ThrowNotImplementing(cx, args);
  }
  if (args.length() < unsigned(required)) {
    // (a Node member's receiver, unchecked above, comes first: Web IDL's step 2 before step 5)
    if (slot == SLOT_NODE && !NodeOf(args.thisv())) {
      bool isAttr;
      if (!IsAttrValue(cx, args.thisv(), &isAttr)) return false;
      if (!isAttr) return ThrowNotImplementing(cx, args);
    }
    JS::RootedString fid(cx, JS_GetMaybePartialFunctionId(JS_GetObjectFunction(callee)));
    JS::UniqueChars member = fid ? JS_EncodeStringToUTF8(cx, fid) : nullptr;
    return ThrowTypeError(cx, "%s.%s: At least %d argument%s required, but only %u passed", TrampolineInterface(slot),
                          member ? member.get() : "", required, required == 1 ? "" : "s", args.length());
  }
  JSNative native = reinterpret_cast<JSNative>(js::GetFunctionNativeReserved(callee, TRAMPOLINE_NATIVE).toPrivate());
  return native(cx, argc, vp);
}

static JSObject* NewTrampoline(JSContext* cx, JSNative native, unsigned nargs, const char* name, int slot, int required) {
  JSFunction* fun = js::NewFunctionWithReserved(cx, MemberTrampoline, nargs, 0, name);
  if (!fun) return nullptr;
  JSObject* obj = JS_GetFunctionObject(fun);
  js::SetFunctionNativeReserved(obj, TRAMPOLINE_NATIVE, JS::PrivateValue(reinterpret_cast<void*>(native)));
  js::SetFunctionNativeReserved(obj, TRAMPOLINE_CHECK, JS::Int32Value(int32_t(slot | (required << 16))));
  return obj;
}

// JS_DefineFunctions and JS_DefineProperties for the prototype of node interface `slot`, with the
// checks above; any other prototype gets the natives as they are
static bool DefineFunctionsChecked(JSContext* cx, JS::HandleObject proto, const JSFunctionSpec* fns, int slot) {
  if (slot < 0) return JS_DefineFunctions(cx, proto, fns);
  for (; fns->name; fns++) {
    const char* name = fns->name.string();
    JS::RootedObject fun(cx, NewTrampoline(cx, fns->call.op, fns->nargs, name, slot, fns->nargs));
    if (!fun || !JS_DefineProperty(cx, proto, name, fun, fns->flags)) return false;
  }
  return true;
}
static bool DefinePropertiesChecked(JSContext* cx, JS::HandleObject proto, const JSPropertySpec* props, int slot) {
  if (slot < 0 || slot == SLOT_NODE) return JS_DefineProperties(cx, proto, props);
  for (; props->name; props++) {
    const char* name = props->name.string();
    std::string label = std::string("get ") + name;
    JS::RootedObject getter(cx), setter(cx);
    if (JSNative op = props->u.accessors.getter.native.op) {
      if (!(getter = NewTrampoline(cx, op, 0, label.c_str(), slot, 0))) return false;
    }
    if (JSNative op = props->u.accessors.setter.native.op) {
      label[0] = 's';
      if (!(setter = NewTrampoline(cx, op, 1, label.c_str(), slot, 0))) return false;
    }
    if (!JS_DefineProperty(cx, proto, name, getter, setter, props->attributes())) return false;
  }
  return true;
}

static bool DefineInterface(JSContext* cx, JS::HandleObject global, const char* name, int slot, int parent_slot,
                            const JSPropertySpec* props, const JSFunctionSpec* fns,
                            const JSPropertySpec* props2 = nullptr, const JSFunctionSpec* fns2 = nullptr,
                            JSNative constructor = Illegal_constructor, unsigned ctorLength = 0) {
  JS::RootedObject parent(cx);
  if (parent_slot >= 0) parent = &JS::GetReservedSlot(global, parent_slot).toObject();
  else parent = JS::GetRealmObjectPrototype(cx);
  JS::RootedObject proto(cx, JS_NewObjectWithGivenProto(cx, nullptr, parent));
  if (!proto) return false;
  // the node interfaces' members get the checks; MutationObserver's and CustomElementRegistry's
  // natives check their own `this`
  int checked = slot == SLOT_MUTATION_OBSERVER || slot == SLOT_MUTATION_RECORD || slot == SLOT_CUSTOM_ELEMENT_REGISTRY ||
                slot == SLOT_WINDOW || slot == SLOT_EVENT_TARGET ? -1 : slot;
  if ((props && !DefinePropertiesChecked(cx, proto, props, checked)) || (fns && !DefineFunctionsChecked(cx, proto, fns, checked)) ||
      (props2 && !DefinePropertiesChecked(cx, proto, props2, checked)) ||
      (fns2 && !DefineFunctionsChecked(cx, proto, fns2, checked))) {
    return false;
  }
  JSFunction* fun = JS_NewFunction(cx, constructor, ctorLength, JSFUN_CONSTRUCTOR, name);
  if (!fun) return false;
  JS::RootedObject ctor(cx, JS_GetFunctionObject(fun));
  // "length" and "name" before "prototype", the order of Web IDL's #interface-object steps
  JS::RootedValue ignored(cx);
  if (!JS_GetProperty(cx, ctor, "length", &ignored) || !JS_GetProperty(cx, ctor, "name", &ignored)) return false;
  if (!JS_DefineProperty(cx, ctor, "prototype", proto, JSPROP_PERMANENT | JSPROP_READONLY) ||
      !JS_DefineProperty(cx, proto, "constructor", ctor, 0) || !JS_DefineProperty(cx, global, name, ctor, 0)) {
    return false;
  }
  // its class string for Object.prototype.toString (Web IDL #js-interface-prototype-object:
  // non-writable, non-enumerable, configurable)
  JS::RootedId tag(cx, JS::PropertyKey::Symbol(JS::GetWellKnownSymbol(cx, JS::SymbolCode::toStringTag)));
  JS::RootedValue tagValue(cx);
  if (!NewString(cx, name, strlen(name), &tagValue) || !JS_DefinePropertyById(cx, proto, tag, tagValue, JSPROP_READONLY)) {
    return false;
  }
  JS_SetReservedSlot(global, slot, JS::ObjectValue(*proto));
  return true;
}

// The HTML element interfaces below HTMLElement are made on first use, as a Firefox window makes
// its interface objects (its resolve hook, WebIDLGlobalNameHash): when script names one on the
// global, or when an element of it gets its reflector. All 71 up front cost a page about 0.025 MB
// of realm and zone. Their members are written in bridge.js.
// The interface EnsureHTMLInterface is making, while it makes it: defining its name on the global
// asks the resolve hook first, which must not make a second one (with no resolve of that name under
// way, as when a reflector needs the interface, nothing else stops it)
static thread_local JSObject* sMakingGlobal = nullptr;
static thread_local int sMakingInterface = -1;

static bool EnsureHTMLInterface(JSContext* cx, JS::HandleObject global, int i) {
  if (JS::GetReservedSlot(global, SLOT_HTML_INTERFACES + i).isObject()) return true;
  if (sMakingGlobal == global && sMakingInterface == i) return true;
  int parent = kHTMLInterfaceParents[i];
  if (parent >= 0 && !EnsureHTMLInterface(cx, global, parent)) return false;
  // the native members of the few interfaces that have some
  const JSPropertySpec* props = !strcmp(kHTMLInterfaceNames[i], "HTMLTemplateElement") ? kHTMLTemplateElementProps : nullptr;
  const JSFunctionSpec* fns = !strcmp(kHTMLInterfaceNames[i], "HTMLSlotElement") ? kHTMLSlotElementFns : nullptr;
  JSObject* outerGlobal = sMakingGlobal;
  int outerInterface = sMakingInterface;
  sMakingGlobal = global;
  sMakingInterface = i;
  // (each has Web IDL's [HTMLConstructor] but HTMLMediaElement, an abstract interface)
  bool made = DefineInterface(cx, global, kHTMLInterfaceNames[i], SLOT_HTML_INTERFACES + i,
                              parent < 0 ? SLOT_HTML_ELEMENT : SLOT_HTML_INTERFACES + parent, props, fns, nullptr, nullptr,
                              strcmp(kHTMLInterfaceNames[i], "HTMLMediaElement") ? HTMLConstructor : Illegal_constructor);
  sMakingGlobal = outerGlobal;
  sMakingInterface = outerInterface;
  if (!made) return false;
  // then what the runtime writes in JS on it (task 4c904): prelude.js's htmlInterfaceMade, with the
  // name and the interface object just made (absent while the window's prelude.js has not loaded)
  JS::RootedObject proto(cx, &JS::GetReservedSlot(global, SLOT_HTML_INTERFACES + i).toObject());
  JS::RootedValue ctor(cx);
  JS::RootedString name(cx, JS_NewStringCopyZ(cx, kHTMLInterfaceNames[i]));
  if (!name) return false;
  {
    JSAutoRealm ar(cx, global);
    if (!JS_GetProperty(cx, proto, "constructor", &ctor)) return false;
  }
  JS::RootedValueArray<2> args(cx);
  args[0].setString(name);
  args[1].set(ctor);
  CallWindowHook(cx, global, "htmlInterfaceMade", args);
  // (task b9d00) its state as made, for a checkpoint of a window that made it after its baseline
  CheckpointMade(cx, global, {kHTMLInterfaceNames[i]});
  return true;
}

// __mrtHTMLInterfaceMade(name): whether this window has made HTML element interface `name`; never
// makes it (prelude.js's onHTMLInterface)
static bool Global_mrtHTMLInterfaceMade(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setBoolean(false);
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  if (!args.get(0).isString()) return true;
  JS::RootedString str(cx, args[0].toString());
  for (int i = 0; i < HTML_INTERFACE_COUNT; i++) {
    bool same;
    if (!JS_StringEqualsAscii(cx, str, kHTMLInterfaceNames[i], &same)) return false;
    if (same) {
      args.rval().setBoolean(JS::GetReservedSlot(global, SLOT_HTML_INTERFACES + i).isObject());
      return true;
    }
  }
  return true;
}

// __mrtBindingsLoaded(): the end of this window's bridge.js (Global_enumerate)
static bool Global_mrtBindingsLoaded(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::SetReservedSlot(JS::CurrentGlobalOrNull(cx), SLOT_BINDINGS_LOADED, JS::TrueValue());
  args.rval().setUndefined();
  return true;
}

#include "native_interfaces.h"
static_assert(kNativeSlotBase == kRegistrySlotBase, "one registry slot base");
static const char* NativeInterfaceName(int i) { return kNativeInterfaces[i].name; }

// Enumerating a window's own properties names its standard classes and, once its bindings have
// loaded, every HTML element interface, which the resolve hook then makes, as a Firefox window's
// enumerate hook names every interface (WebIDLGlobalNameHash::GetNames). Not for for-in and the
// other enumerable-only walks: an interface object is not enumerable. While bridge.js loads, its own
// walks of the global see only the interfaces made so far.
static bool Global_enumerate(JSContext* cx, JS::HandleObject obj, JS::MutableHandleIdVector properties, bool enumerableOnly) {
  if (!JS_NewEnumerateStandardClasses(cx, obj, properties, enumerableOnly)) return false;
  if (enumerableOnly || !JS::GetReservedSlot(obj, SLOT_BINDINGS_LOADED).isTrue()) return true;
  if (!EnumerateNativeInterfaces(cx, obj, properties)) return false;
  for (int i = 0; i < HTML_INTERFACE_COUNT; i++) {
    if (JS::GetReservedSlot(obj, SLOT_HTML_INTERFACES + i).isObject()) continue;
    JSString* str = JS_AtomizeAndPinString(cx, kHTMLInterfaceNames[i]);
    if (!str || !properties.append(JS::PropertyKey::NonIntAtom(str))) return false;
  }
  return true;
}

static std::vector<MrtJs::FrameWindow*> ChildWindows(uint32_t aDoc);
static bool SetGlobal(JSContext* cx, JSObject* aGlobal, JS::MutableHandleValue rval);

// window[i]: the i-th frame of the window, as WindowProxy's indexed getter (nsGlobalWindowOuter::
// IndexedGetterOuter) gives it; the getter is made by the resolve hook when a frame first is at i.
static bool FrameIndexGetter(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  size_t i = size_t(js::GetFunctionNativeReserved(&args.callee(), 0).toInt32());
  JSObject* win = args.thisv().isObject() ? js::ToWindowIfWindowProxy(&args.thisv().toObject()) : JS::CurrentGlobalOrNull(cx);
  MrtJs::FrameWindow* w = FrameWindowOf(win);
  std::vector<MrtJs::FrameWindow*> frames = ChildWindows(w ? w->doc : 1);
  if (i >= frames.size()) {
    args.rval().setUndefined();
    return true;
  }
  return ViewOfWindow(cx, *frames[i]->global, args.rval());
}

// (task d1db6) A property just added to a window's global: when it is a standard class put there after
// the window's checkpoint baseline, its state as made (CheckpointMade). The engine puts a class there
// as it makes it, whether the page named it (Global_resolve) or the engine needed it itself (the
// RangeError it throws), with the class complete. Nothing but a slot test for a window without a
// checkpoint store.
static bool Global_addProperty(JSContext* cx, JS::HandleObject obj, JS::HandleId id, JS::HandleValue v) {
  if (!v.isObject() || !id.isAtom() || !JS::GetReservedSlot(obj, SLOT_CHECKPOINT_BASELINE).isObject()) return true;
  if (JS_IdToProtoKey(cx, id) == JSProto_Null) return true;
  std::string name;
  JSLinearString* text = id.toLinearString();
  for (size_t k = 0; k < JS::GetLinearStringLength(text); k++) name += char(JS::GetLinearStringCharAt(text, k));
  JS::RootedObject seed(cx, &v.toObject());
  CheckpointMade(cx, obj, {name}, seed);
  return true;
}

static bool Global_resolve(JSContext* cx, JS::HandleObject obj, JS::HandleId id, bool* resolvedp) {
  if (id.isInt() && id.toInt() >= 0 && tJs && !tJs->windows.empty()) {
    MrtJs::FrameWindow* w = FrameWindowOf(obj);
    if (size_t(id.toInt()) < ChildWindows(w ? w->doc : 1).size()) {
      JSFunction* fn = js::NewFunctionWithReserved(cx, FrameIndexGetter, 0, 0, "get");
      if (!fn) return false;
      js::SetFunctionNativeReserved(JS_GetFunctionObject(fn), 0, JS::Int32Value(id.toInt()));
      JS::RootedObject getter(cx, JS_GetFunctionObject(fn));
      if (!JS_DefinePropertyById(cx, obj, id, getter, nullptr, JSPROP_ENUMERATE)) return false;
      *resolvedp = true;
      return true;
    }
  }
  if (!JS_ResolveStandardClass(cx, obj, id, resolvedp)) return false;
  // (a standard class first named: recorded as made by Global_addProperty, as it was put on the global)
  if (*resolvedp && id.isString()) return true;
  // the registry's interfaces (native_interfaces.h), the first time their name is asked for
  if (!*resolvedp && id.isString()) {
    if (!ResolveNativeInterface(cx, obj, id.toLinearString(), resolvedp)) return false;
    if (*resolvedp) return true;
  }
  // only once InitGlobal has made HTMLElement, their parent
  if (*resolvedp || !id.isString() || !JS::GetReservedSlot(obj, SLOT_HTML_ELEMENT).isObject()) return true;
  JSLinearString* name = id.toLinearString();
  for (int i = 0; i < HTML_INTERFACE_COUNT; i++) {
    if (JS_LinearStringEqualsAscii(name, kHTMLInterfaceNames[i])) {
      // (the one being made, defining its name: nothing to resolve)
      if (sMakingGlobal == obj && sMakingInterface == i) return true;
      if (!EnsureHTMLInterface(cx, obj, i)) return false;
      *resolvedp = true;
      return true;
    }
  }
  return true;
}

// Whether the resolve hook may define `id`: the standard classes, and any name starting "HTML".
static bool Global_mayResolve(const JSAtomState& names, jsid id, JSObject* maybeObj) {
  // window[i], a frame (Global_resolve)
  if (id.isInt()) return true;
  if (JS_MayResolveStandardClass(names, id, maybeObj)) return true;
  if (!id.isString()) return false;
  JSLinearString* s = id.toLinearString();
  if (MayResolveNativeInterface(s)) return true;
  return JS::GetLinearStringLength(s) > 4 && JS::GetLinearStringCharAt(s, 0) == 'H' &&
         JS::GetLinearStringCharAt(s, 1) == 'T' && JS::GetLinearStringCharAt(s, 2) == 'M' &&
         JS::GetLinearStringCharAt(s, 3) == 'L';
}

// The argument, a string, as UTF-16 (nsString).
static bool ArgUTF16(JSContext* cx, JS::HandleValue v, std::u16string& out) {
  JS::RootedString str(cx, JS::ToString(cx, v));
  if (!str) return false;
  out.resize(JS_GetStringLength(str));
  return JS_CopyStringChars(cx, mozilla::Range<char16_t>(out.data(), out.size()), str);
}

// __mrtCompileEventHandler(element, scope, name, argNames, body, url): the function of an event
// handler content attribute (EventListenerManager::CompileEventHandlerInternal), compiled in the
// realm of the element's document's window, or null when that document has no window.
//
// `scope` lists the objects the body sees as `with` environments, innermost first (Gecko's
// GetEnvironmentChainForElement: the element, its form, the document), honoring @@unscopables; it is
// empty for a handler forwarded from <body> to the window. The function is named `name` (onclick),
// takes `argNames`, and its body starts on line 1 of `url` (Gecko compiles from line 0, whose line
// is the generated function header). A SyntaxError is thrown in the caller's realm.
NATIVE(Global_mrtCompileEventHandler) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t el = NodeOf(args.get(0));
  JSObject* winObj = el ? WindowGlobalForDoc(mrt_dom_node_document(tJs->host, el)) : nullptr;
  if (!winObj || !args.get(1).isObject() || !args.get(3).isObject()) {
    args.rval().setNull();
    return true;
  }
  JS::RootedObject win(cx, winObj);
  std::string name, url;
  std::u16string body;
  if (!ArgUTF8(cx, args.get(2), name) || !ArgUTF16(cx, args.get(4), body) || !ArgUTF8(cx, args.get(5), url)) return false;
  JS::RootedObject scopeList(cx, &args.get(1).toObject()), nameList(cx, &args.get(3).toObject());
  uint32_t scopeCount = 0, nameCount = 0;
  if (!JS::GetArrayLength(cx, scopeList, &scopeCount) || !JS::GetArrayLength(cx, nameList, &nameCount)) return false;
  JS::RootedObjectVector scopes(cx);
  JS::RootedValue v(cx);
  for (uint32_t i = 0; i < scopeCount; i++) {
    if (!JS_GetElement(cx, scopeList, i, &v)) return false;
    if (v.isObject() && !scopes.append(&v.toObject())) return false;
  }
  std::vector<std::string> names(nameCount);
  for (uint32_t i = 0; i < nameCount; i++) {
    if (!JS_GetElement(cx, nameList, i, &v) || !ArgUTF8(cx, v, names[i])) return false;
  }
  std::vector<const char*> argNames;
  for (const std::string& n : names) argNames.push_back(n.c_str());

  JS::RootedValue result(cx), error(cx);
  bool ok;
  {
    JSAutoRealm ar(cx, win);
    JS::EnvironmentChain envChain(cx, JS::SupportUnscopables::Yes);
    for (size_t i = 0; i < scopes.length(); i++) {
      JS::RootedObject scope(cx, scopes[i]);
      if (!JS_WrapObject(cx, &scope) || !envChain.append(scope)) return false;
    }
    JS::CompileOptions options(cx);
    options.setIntroductionType("eventHandler").setFileAndLine(url.c_str(), 0);
    JS::SourceText<char16_t> source;
    JSFunction* fun = nullptr;
    ok = source.init(cx, body.data(), body.size(), JS::SourceOwnership::Borrowed) &&
         (fun = JS::CompileFunction(cx, envChain, options, name.c_str(), unsigned(argNames.size()), argNames.data(), source));
    if (ok) result.setObject(*JS_GetFunctionObject(fun));
    else if (!JS_GetPendingException(cx, &error)) return false;
    else JS_ClearPendingException(cx);
  }
  if (!ok) {
    if (!JS_WrapValue(cx, &error)) return false;
    JS_SetPendingException(cx, error);
    return false;
  }
  if (!JS_WrapValue(cx, &result)) return false;
  args.rval().set(result);
  return true;
}

static bool NewUTF16(JSContext* cx, const std::u16string& s, JS::MutableHandleValue rval) {
  JSString* str = JS_NewUCStringCopyN(cx, s.data(), s.size());
  if (!str) return false;
  rval.setString(str);
  return true;
}

// ---- XPath (Gecko's dom/xslt/xpath in glue/xpath; the interfaces are native_xpath.h's) ----
//
// An XPathExpression owns its parsed expression. An iterator XPathResult observes its first node's
// document as Gecko's XPathResult does (an nsIMutationObserver from SetExprResult until the first
// change): its watch record is in tJs->xpathResults while the result lives, and the DOM's
// notifications (Notify* above) mark it invalid. Nothing is walked while the table is empty.

struct XPathResultWatch {
  uint32_t document;     // the observed document (mDocument), 0 once invalidated
  uint32_t contextNode;  // the context node (mContextNode), 0 for an Attr
  bool invalid;          // mInvalidIteratorState
  size_t index;
};

// XPathResult's mutation notifications for a change at aNode (an element whose attribute changes, a
// character data node, or the parent of a child added or removed): XPathResult::Invalidate with
// aNode as the change root (none for a child of a document, which nsIContent::GetParent does not
// give), for each result whose document observes aNode (its shadow-including root).
static void InvalidateXPathResults(uint32_t aNode) {
  if (tJs->xpathResults.empty()) return;
  uint32_t root = aNode;
  for (;;) {
    uint32_t parent = ParentNode(root);
    if (!parent && mrt_dom_kind(tJs->host, root) == KIND_SHADOW_ROOT) parent = mrt_dom_link(tJs->host, root, LINK_HOST);
    if (!parent) break;
    root = parent;
  }
  uint32_t changeRoot = mrt_dom_kind(tJs->host, aNode) == KIND_DOCUMENT ? 0 : aNode;
  for (XPathResultWatch* w : tJs->xpathResults) {
    if (!w->document || w->document != root) continue;
    // If the changes are happening in a different anonymous trees, no invalidation should happen
    // (nsContentUtils::IsInSameAnonymousTree: the same GetContainingShadow).
    if (changeRoot && ContainingShadow(w->contextNode) != ContainingShadow(changeRoot)) continue;
    w->invalid = true;
    w->document = 0;
  }
}

// XPathEvaluator, XPathExpression, XPathResult and Document's XPathEvaluatorMixin (stage 7c)
#include "native_xpath.h"

// ---- XSLTProcessor's engine (glue/xpath, mrt_xslt.h; bindings in native_xslt.h) ----

// The engine's calls back into bridge.js during one compile or transform: `host` is bridge.js's
// object with load(uri) (a Document, or null; throws for a failed load), regexp(op, string, regex,
// flags, replace), resolve(href, base) (a URL, or null) and collate(op, locale, a, b). An exception they throw is reported nowhere and
// fails the engine's call as Gecko's XPConnect does; `failed` remembers an exception still pending.
struct XSLTHostCall {
  JSContext* cx;
  JS::HandleObject host;
};
static bool XSLTHostInvoke(XSLTHostCall* call, const char* name, JS::HandleValueArray args, JS::MutableHandleValue rval) {
  JSContext* cx = call->cx;
  JS::RootedValue f(cx);
  if (!JS_GetProperty(cx, call->host, name, &f) || !JS::Call(cx, call->host, f, args, rval)) {
    JS_ClearPendingException(cx);
    return false;
  }
  return true;
}
static uint32_t XSLTLoadDocument(void* aClosure, const std::u16string& aURI, uint32_t* aResult) {
  auto* call = static_cast<XSLTHostCall*>(aClosure);
  JSContext* cx = call->cx;
  JS::RootedValue uri(cx), rval(cx);
  *aResult = 0x80004005;  // NS_ERROR_FAILURE, nsSyncLoadService's for a failed load
  if (!NewUTF16(cx, aURI, &uri) || !XSLTHostInvoke(call, "load", JS::HandleValueArray(uri), &rval)) return 0;
  uint32_t doc = NodeOf(rval);
  return doc && mrt_dom_kind(tJs->host, doc) == KIND_DOCUMENT ? doc : 0;
}
static bool XSLTRegExp(void* aClosure, int aOp, const std::u16string& aString, const std::u16string& aRegex,
                       const std::u16string& aFlags, const std::u16string& aReplace, std::vector<std::u16string>& aOut) {
  auto* call = static_cast<XSLTHostCall*>(aClosure);
  JSContext* cx = call->cx;
  JS::RootedValueArray<5> argv(cx);
  argv[0].setInt32(aOp);
  if (!NewUTF16(cx, aString, argv[1]) || !NewUTF16(cx, aRegex, argv[2]) || !NewUTF16(cx, aFlags, argv[3]) ||
      !NewUTF16(cx, aReplace, argv[4])) {
    JS_ClearPendingException(cx);
    return false;
  }
  JS::RootedValue rval(cx);
  if (!XSLTHostInvoke(call, "regexp", argv, &rval)) return false;
  // match: an array of strings; replace: a string; test: a boolean
  if (rval.isBoolean()) {
    if (rval.toBoolean()) aOut.emplace_back();
    return true;
  }
  if (rval.isString()) {
    aOut.emplace_back();
    return ArgUTF16(cx, rval, aOut.back()) || (JS_ClearPendingException(cx), false);
  }
  if (!rval.isObject()) return true;
  JS::RootedObject array(cx, &rval.toObject());
  uint32_t length = 0;
  if (!JS::GetArrayLength(cx, array, &length)) {
    JS_ClearPendingException(cx);
    return false;
  }
  JS::RootedValue v(cx);
  for (uint32_t i = 0; i < length; i++) {
    aOut.emplace_back();
    if (!JS_GetElement(cx, array, i, &v) || !ArgUTF16(cx, v, aOut.back())) {
      JS_ClearPendingException(cx);
      return false;
    }
  }
  return true;
}
static int32_t XSLTCollate(void* aClosure, int aOp, const std::string& aLocale, const std::u16string& a,
                           const std::u16string& b) {
  auto* call = static_cast<XSLTHostCall*>(aClosure);
  JSContext* cx = call->cx;
  JS::RootedValueArray<4> argv(cx);
  argv[0].setInt32(aOp);
  JSString* locale = JS_NewStringCopyN(cx, aLocale.data(), aLocale.size());
  if (!locale || !NewUTF16(cx, a, argv[2]) || !NewUTF16(cx, b, argv[3])) {
    JS_ClearPendingException(cx);
    return 0;
  }
  argv[1].setString(locale);
  JS::RootedValue rval(cx);
  if (!XSLTHostInvoke(call, "collate", argv, &rval)) return 0;
  return rval.isNumber() ? int32_t(rval.toNumber()) : 0;
}
static bool XSLTResolve(void* aClosure, const std::u16string& aHref, const std::u16string& aBase, std::u16string& aOut) {
  auto* call = static_cast<XSLTHostCall*>(aClosure);
  JSContext* cx = call->cx;
  JS::RootedValueArray<2> argv(cx);
  if (!NewUTF16(cx, aHref, argv[0]) || !NewUTF16(cx, aBase, argv[1])) {
    JS_ClearPendingException(cx);
    return false;
  }
  JS::RootedValue rval(cx);
  if (!XSLTHostInvoke(call, "resolve", argv, &rval) || !rval.isString()) return false;
  return ArgUTF16(cx, rval, aOut) || (JS_ClearPendingException(cx), false);
}
static mrt_xslt::Hooks XSLTHooks(XSLTHostCall* call) {
  mrt_xslt::Hooks hooks;
  hooks.mClosure = call;
  hooks.mLoadDocument = XSLTLoadDocument;
  hooks.mRegExp = XSLTRegExp;
  hooks.mResolve = XSLTResolve;
  hooks.mCollate = XSLTCollate;
  return hooks;
}

// __mrtSessionStorage(origin, op, key, value): SessionStorage's methods over the origin's cache.
// op: "length", "key" (key is the index), "getItem", "setItem" (false if the quota is exceeded:
// the caller throws QuotaExceededError), "removeItem", "clear", "names" (GetSupportedNames).
// "clearAll" empties every origin's cache, whatever `origin` is.
static bool Global_mrtSessionStorage(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  std::string origin, op;
  if (!ArgUTF8(cx, args.get(0), origin) || !ArgUTF8(cx, args.get(1), op)) return false;
  if (op == "clearAll") {
    tJs->sessionStorage.clear();
    args.rval().setUndefined();
    return true;
  }
  SessionStorageCache& cache = tJs->sessionStorage[origin];
  std::u16string key, value;
  if (op == "length") {
    args.rval().setNumber(cache.Length());
  } else if (op == "key") {
    // the index is an unsigned long, converted by the caller (ToUint32)
    double index;
    if (!JS::ToNumber(cx, args.get(2), &index)) return false;
    if (!(index >= 0) || index >= cache.Length() || !cache.Key(uint32_t(index), key)) {
      args.rval().setNull();
      return true;
    }
    return NewUTF16(cx, key, args.rval());
  } else if (op == "getItem") {
    if (!ArgUTF16(cx, args.get(2), key)) return false;
    if (!cache.GetItem(key, value)) {
      args.rval().setNull();
      return true;
    }
    return NewUTF16(cx, value, args.rval());
  } else if (op == "setItem") {
    if (!ArgUTF16(cx, args.get(2), key) || !ArgUTF16(cx, args.get(3), value)) return false;
    args.rval().setBoolean(cache.SetItem(key, value) != SessionStorageCache::kQuotaExceeded);
  } else if (op == "removeItem") {
    if (!ArgUTF16(cx, args.get(2), key)) return false;
    cache.RemoveItem(key);
    args.rval().setUndefined();
  } else if (op == "clear") {
    cache.Clear();
    args.rval().setUndefined();
  } else if (op == "names") {
    JS::RootedObject names(cx, JS::NewArrayObject(cx, cache.Length()));
    if (!names) return false;
    JS::RootedValue name(cx);
    for (uint32_t i = 0; i < cache.Length(); i++) {
      if (!cache.Key(i, key) || !NewUTF16(cx, key, &name) || !JS_SetElement(cx, names, i, name)) return false;
    }
    args.rval().setObject(*names);
  } else {
    JS_ReportErrorASCII(cx, "__mrtSessionStorage: unknown op");
    return false;
  }
  return true;
}

size_t mrt_js_session_storage_bytes(MrtJs* js) {
  size_t n = 0;
  for (auto& [origin, cache] : js->sessionStorage) n += origin.capacity() + cache.SizeOfExcludingThis();
  return n;
}

// XSLTProcessor (stage 7d)
#include "native_xslt.h"

static bool Global_mrtWindows(JSContext* cx, unsigned argc, JS::Value* vp);
static bool Global_mrtPostMessage(JSContext* cx, unsigned argc, JS::Value* vp);
static bool Global_mrtWithIncumbent(JSContext* cx, unsigned argc, JS::Value* vp);
static bool Global_mrtReportException(JSContext* cx, unsigned argc, JS::Value* vp);
static bool Global_mrtCallListener(JSContext* cx, unsigned argc, JS::Value* vp);
static bool Global_mrtInvoke(JSContext* cx, unsigned argc, JS::Value* vp);
static bool Global_mrtSetLegacyHook(JSContext* cx, unsigned argc, JS::Value* vp);

// `doc`: the window's document (1, the page's, for the page's window). A frame's `document` can be
// replaced when it navigates away from its initial about:blank (the window is reused, as Gecko
// reuses the inner window then).
static bool Global_mrtWorker(JSContext* cx, unsigned argc, JS::Value* vp);
static bool Global_mrtBlobURL(JSContext* cx, unsigned argc, JS::Value* vp);
static bool Global_mrtIntegrity(JSContext* cx, unsigned argc, JS::Value* vp);
static bool Global_mrtCompression(JSContext* cx, unsigned argc, JS::Value* vp);
static bool Global_mrtDebuggerEval(JSContext* cx, unsigned argc, JS::Value* vp);
static bool Global_mrtFramePolicy(JSContext* cx, unsigned argc, JS::Value* vp);

static bool Global_mrtImplements(JSContext* cx, unsigned argc, JS::Value* vp);
static bool Global_mrtRealmOf(JSContext* cx, unsigned argc, JS::Value* vp);

// __mrtFunctionName(f): the name the engine gave function `f` when it was made, with an accessor's
// "get " or "set " ("" for none), or undefined for anything else (a bound function, a proxy). Reading
// it does not resolve f's lazy `name` property, which reading f.name does: prelude.js's nameMembers
// asks this first and so leaves the functions it does not rename as they were (most are the C++
// layer's accessors; resolving their names was about 0.07 MB per window, GAPS B148).
static bool Global_mrtFunctionName(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  if (!args.get(0).isObject() || !JS_ObjectIsFunction(&args[0].toObject())) return true;
  JS::RootedFunction fun(cx, JS_GetObjectFunction(&args[0].toObject()));
  JS::RootedString name(cx);
  if (!JS_GetFunctionId(cx, fun, &name)) return false;
  args.rval().setString(name ? name.get() : JS_GetEmptyString(cx));
  return true;
}

// ---- interface objects of the interfaces the glue writes in JS (GAPS B289) ----
//
// SpiderMonkey gives a class its "prototype" when it makes it and its "length" and "name" when they
// are first asked for, so a JS class's own keys start prototype, length, name; Gecko's interface
// objects are natives with length, name, prototype. prelude.js's shapeInterface replaces such an
// interface object with a native made here, which forwards each call and construction to the JS one.
// A construction of the native itself passes the JS function as NewTarget, so the glue's
// `new.target === C` checks keep seeing their own C; a subclass's NewTarget is passed on as it is.
static bool InterfaceForwarder(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject callee(cx, &args.callee());
  JS::RootedValue target(cx, js::GetFunctionNativeReserved(callee, 0));
  JS::RootedValueVector argv(cx);
  if (!argv.append(args.array(), args.length())) return false;
  if (!args.isConstructing()) {
    return JS::Call(cx, JS::UndefinedHandleValue, target, argv, args.rval());
  }
  JS::RootedObject newTarget(cx, &args.newTarget().toObject());
  if (newTarget == callee) newTarget = &target.toObject();
  JS::RootedObject result(cx);
  if (!JS::Construct(cx, target, newTarget, argv, &result)) return false;
  args.rval().setObject(*result);
  return true;
}

// __mrtInterfaceObject(f, name, length): a native constructor named `name` with `length`, that
// forwards to function `f` (InterfaceForwarder); its other properties are the caller's to define
static bool Global_mrtInterfaceObject(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!args.get(0).isObject() || !JS::IsConstructor(&args[0].toObject()) || !args.get(1).isString()) {
    JS_ReportErrorASCII(cx, "__mrtInterfaceObject: a constructor and a name are required");
    return false;
  }
  JS::RootedString nameString(cx, args[1].toString());
  JS::UniqueChars name = JS_EncodeStringToUTF8(cx, nameString);
  if (!name) return false;
  uint32_t length = args.get(2).isInt32() && args[2].toInt32() >= 0 ? uint32_t(args[2].toInt32()) : 0;
  JSFunction* fun = js::NewFunctionWithReserved(cx, InterfaceForwarder, length, JSFUN_CONSTRUCTOR, name.get());
  if (!fun) return false;
  JS::RootedObject funObj(cx, JS_GetFunctionObject(fun));
  js::SetFunctionNativeReserved(funObj, 0, args[0]);
  args.rval().setObject(*funObj);
  return true;
}

// __mrtImmutablePrototype(o): gives object `o` an immutable [[Prototype]] (ECMAScript's immutable
// prototype exotic objects: setting the one it has succeeds, any other fails). Web IDL makes the
// global's prototype chain so (#interface-prototype-object, #named-properties-object): the window,
// Window.prototype and EventTarget.prototype (bridge.js's lockPrototypes).
static bool Global_mrtImmutablePrototype(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  if (!args.get(0).isObject()) return true;
  JS::RootedObject obj(cx, &args[0].toObject());
  bool succeeded;
  return JS_SetImmutablePrototype(cx, obj, &succeeded);
}

// __mrtPiece(name): this window's instance of the piece `name` of bridge.js (task 4c904; DESIGN
// "Bindings made on first use") or prelude.js (task c395e): the function lib.rs made of the piece's
// text, compiled once per runtime as the window scripts are (their stencils are shared between
// globals) and instantiated in the caller's realm. Its functions are its file's (the filename and
// line numbers are the piece's place in it),
// so they stringify as native (IsRuntimeFunction). Throws for a name the build does not know.
static bool Global_mrtPiece(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedString nameStr(cx, JS::ToString(cx, args.get(0)));
  if (!nameStr) return false;
  JS::UniqueChars name = JS_EncodeStringToUTF8(cx, nameStr);
  if (!name) return false;
  size_t len = 0;
  uint32_t line = 1;
  int32_t inPrelude = 0;
  const char* src = mrt_js_piece_source(name.get(), strlen(name.get()), &len, &line, &inPrelude);
  if (!src) {
    JS_ReportErrorUTF8(cx, "bridge.js and prelude.js have no piece %s", name.get());
    return false;
  }
  JS::CompileOptions options(cx);
  options.setFileAndLine(inPrelude ? "prelude.js" : "bridge.js", line);
  RefPtr<JS::Stencil>& stencil = tJs->pieceStencils[name.get()];
  if (!stencil) {
    JS::SourceText<mozilla::Utf8Unit> text;
    if (!text.init(cx, src, len, JS::SourceOwnership::Borrowed)) return false;
    stencil = JS::CompileGlobalScriptToStencil(cx, options, text);
    if (!stencil) return false;
  }
  JS::InstantiateOptions instantiate(options);
  JS::RootedScript script(cx, JS::InstantiateGlobalStencil(cx, instantiate, stencil, nullptr));
  return script && JS_ExecuteScript(cx, script, args.rval());
}

// ---- window.window and window.document, [LegacyUnforgeable] (Window.webidl; GAPS B287) ----
//
// Both are non-configurable accessors of the window itself, as Gecko's bindings make them. A getter
// takes an undefined or null `this` as its own window (Web IDL #dfn-attribute-getter, step 1.1 for a
// [Global] interface) and otherwise needs a window, or a WindowProxy of one (a same-origin wrapper of
// either is looked through), else throws: Object.create(window).window and new Proxy(window,
// {}).document throw. The window `this` names is the one read, so another frame's getter called on
// this window gives this window's document.
static bool WindowOfThis(JSContext* cx, const JS::CallArgs& args, const char* aLabel, JS::MutableHandleObject aWindow) {
  if (args.thisv().isNullOrUndefined()) {
    aWindow.set(JS::GetNonCCWObjectGlobal(&args.callee()));
    return true;
  }
  if (args.thisv().isObject()) {
    JSObject* obj = &args.thisv().toObject();
    if (js::IsCrossCompartmentWrapper(obj)) obj = js::CheckedUnwrapStatic(obj);
    if (obj) obj = js::ToWindowIfWindowProxy(obj);
    if (obj && JS::GetClass(obj) == &kGlobalClass) {
      aWindow.set(obj);
      return true;
    }
  }
  return ThrowTypeError(cx, "'%s' called on an object that does not implement interface Window.", aLabel);
}

static bool Window_getWindow(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject window(cx);
  if (!WindowOfThis(cx, args, "get window", &window)) return false;
  args.rval().setObject(*js::ToWindowProxyIfWindow(window));
  return JS_WrapValue(cx, args.rval());
}

// The window's current document: the page's is document 1, a frame's the one its window holds now
// (FrameWindow::doc, which a frame's navigation in the same window changes)
static bool Window_getDocument(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject window(cx);
  if (!WindowOfThis(cx, args, "get document", &window)) return false;
  MrtJs::FrameWindow* w = FrameWindowOf(window);
  uint32_t doc = w ? w->doc : 1;
  {
    JSAutoRealm ar(cx, window);
    if (!Wrap(cx, doc, args.rval())) return false;
  }
  return JS_WrapValue(cx, args.rval());
}

// Defines `name` on `global` as a [LegacyUnforgeable] read-only attribute whose getter is `aGetter`
static bool DefineUnforgeableGetter(JSContext* cx, JS::HandleObject global, const char* aName, JSNative aGetter) {
  std::string label = std::string("get ") + aName;
  JSFunction* fn = JS_NewFunction(cx, aGetter, 0, 0, label.c_str());
  if (!fn) return false;
  JS::RootedObject getter(cx, JS_GetFunctionObject(fn));
  return JS_DefineProperty(cx, global, aName, getter, nullptr, JSPROP_ENUMERATE | JSPROP_PERMANENT);
}

static bool InitGlobal(JSContext* cx, JS::HandleObject global, uint32_t doc = 1) {
  // No JS::InitRealmStandardClasses: the built-in classes are made on first use by the resolve hook
  // of JS::DefaultGlobalClassOps, as on a Firefox window. Making all of them up front left about
  // 0.1 MB more in the page's realm and zone.
  if (!DefineInterface(cx, global, "EventTarget", SLOT_EVENT_TARGET, -1, nullptr, nullptr, nullptr, nullptr,
                       EventTarget_constructor) ||
      !DefineInterface(cx, global, "Window", SLOT_WINDOW, SLOT_EVENT_TARGET, nullptr, nullptr) ||
      !DefineInterface(cx, global, "Node", SLOT_NODE, SLOT_EVENT_TARGET, kNodeProps, kNodeFns) ||
      !DefineInterface(cx, global, "Element", SLOT_ELEMENT, SLOT_NODE, kElementProps, kElementFns, kParentNodeProps,
                       kParentNodeFns) ||
      !DefineInterface(cx, global, "HTMLElement", SLOT_HTML_ELEMENT, SLOT_ELEMENT, kHTMLElementProps, nullptr, nullptr,
                       nullptr, HTMLConstructor) ||
      !DefineInterface(cx, global, "SVGElement", SLOT_SVG_ELEMENT, SLOT_ELEMENT, nullptr, nullptr, nullptr, nullptr,
                       SVGElement_constructor) ||
      !DefineInterface(cx, global, "SVGGraphicsElement", SLOT_SVG_GRAPHICS_ELEMENT, SLOT_SVG_ELEMENT, nullptr, nullptr, nullptr,
                       nullptr, SVGElement_constructor) ||
      !DefineInterface(cx, global, "SVGAElement", SLOT_SVG_A_ELEMENT, SLOT_SVG_GRAPHICS_ELEMENT, nullptr, nullptr, nullptr, nullptr,
                       SVGElement_constructor) ||
      !DefineInterface(cx, global, "SVGScriptElement", SLOT_SVG_SCRIPT_ELEMENT, SLOT_SVG_ELEMENT, nullptr, nullptr, nullptr,
                       nullptr, SVGElement_constructor) ||
      !DefineInterface(cx, global, "SVGSVGElement", SLOT_SVG_SVG_ELEMENT, SLOT_SVG_GRAPHICS_ELEMENT, nullptr, nullptr, nullptr,
                       nullptr, SVGElement_constructor) ||
      !DefineInterface(cx, global, "SVGTextContentElement", SLOT_SVG_TEXT_CONTENT_ELEMENT, SLOT_SVG_GRAPHICS_ELEMENT, nullptr, nullptr,
                       nullptr, nullptr, SVGElement_constructor) ||
      !DefineInterface(cx, global, "CharacterData", SLOT_CHARACTER_DATA, SLOT_NODE, kCharacterDataProps, nullptr) ||
      !DefineInterface(cx, global, "Text", SLOT_TEXT, SLOT_CHARACTER_DATA, kSlottableProps, nullptr, nullptr, nullptr,
                       Text_constructor) ||
      !DefineInterface(cx, global, "Comment", SLOT_COMMENT, SLOT_CHARACTER_DATA, nullptr, nullptr, nullptr, nullptr,
                       Comment_constructor) ||
      !DefineInterface(cx, global, "CDATASection", SLOT_CDATA_SECTION, SLOT_TEXT, nullptr, nullptr) ||
      !DefineInterface(cx, global, "ProcessingInstruction", SLOT_PROCESSING_INSTRUCTION, SLOT_CHARACTER_DATA,
                       kProcessingInstructionProps, nullptr) ||
      !DefineInterface(cx, global, "Document", SLOT_DOCUMENT, SLOT_NODE, kDocumentProps, kDocumentFns,
                       kParentNodeProps, kParentNodeFns, Document_constructor) ||
      !DefineInterface(cx, global, "XMLDocument", SLOT_XML_DOCUMENT, SLOT_DOCUMENT, nullptr, nullptr) ||
      // Gecko's HTMLDocument.webidl, without its named getter (the document's named access is not built)
      !DefineInterface(cx, global, "HTMLDocument", SLOT_HTML_DOCUMENT, SLOT_DOCUMENT, nullptr, nullptr) ||
      !DefineInterface(cx, global, "DocumentType", SLOT_DOCUMENT_TYPE, SLOT_NODE, kDocumentTypeProps, nullptr) ||
      !DefineInterface(cx, global, "DocumentFragment", SLOT_DOCUMENT_FRAGMENT, SLOT_NODE, kParentNodeProps,
                       kParentNodeFns, nullptr, nullptr, DocumentFragment_constructor) ||
      !DefineInterface(cx, global, "ShadowRoot", SLOT_SHADOW_ROOT, SLOT_DOCUMENT_FRAGMENT, kShadowRootProps,
                       kShadowRootFns) ||
      !DefineInterface(cx, global, "MutationObserver", SLOT_MUTATION_OBSERVER, -1, nullptr, kMutationObserverFns,
                       nullptr, nullptr, MutationObserver_constructor, 1) ||
      !DefineInterface(cx, global, "MutationRecord", SLOT_MUTATION_RECORD, -1, kMutationRecordProps, nullptr) ||
      !DefineInterface(cx, global, "CustomElementRegistry", SLOT_CUSTOM_ELEMENT_REGISTRY, -1, nullptr,
                       kCustomElementRegistryFns)) {
    return false;
  }
  // the HTML element interfaces are made on first use (EnsureHTMLInterface)
  if (!JS_DefineFunction(cx, global, "__mrtRejectionTask", Global_mrtRejectionTask, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtEnterCallback", Global_mrtEnterCallback, 0, 0) ||
      !JS_DefineFunction(cx, global, "__mrtLeaveCallback", Global_mrtLeaveCallback, 0, 0) ||
      !JS_DefineFunction(cx, global, "__mrtStyle", Global_mrtStyle, 5, 0) ||
      !JS_DefineFunction(cx, global, "__mrtComputed", Global_mrtComputed, 4, 0) ||
      !JS_DefineFunction(cx, global, "__mrtBridge", Global_mrtBridge, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtCheckpointServicesOrigin", Global_mrtCheckpointServicesOrigin, 0, 0) ||
      !JS_DefineFunction(cx, global, "__mrtCheckpointBridge", Global_mrtCheckpointBridge, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtMirrorTake", Global_mrtMirrorTake, 0, 0) ||
      !JS_DefineFunction(cx, global, "__mrtAttrAt", Global_mrtAttrAt, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtCompileEventHandler", Global_mrtCompileEventHandler, 6, 0) ||
      !JS_DefineFunction(cx, global, "__mrtSetTarget", Global_mrtSetTarget, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtFormState", Global_mrtFormState, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtFormControl", Global_mrtFormControl, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtSelectOptions", Global_mrtSelectOptions, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtIsRTL", Global_mrtIsRTL, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtSubmitText", Global_mrtSubmitText, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtSetFormState", Global_mrtSetFormState, 3, 0) ||
      !JS_DefineFunction(cx, global, "__mrtSetImageState", Global_mrtSetImageState, 4, 0) ||
      !JS_DefineFunction(cx, global, "__mrtParseFragment", Global_mrtParseFragment, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtCEReactions", Global_mrtCEReactions, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtLink", Global_mrtLink, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtNodeFlags", Global_mrtNodeFlags, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtScriptStarted", Global_mrtScriptStarted, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtParseDocument", Global_mrtParseDocument, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtWriteParser", Global_mrtWriteParser, 3, 0) ||
      !JS_DefineFunction(cx, global, "__mrtParseXML", Global_mrtParseXML, 4, 0) ||
      !JS_DefineFunction(cx, global, "__mrtResponseDocument", Global_mrtResponseDocument, 5, 0) ||
      !JS_DefineFunction(cx, global, "__mrtSheet", Global_mrtSheet, 3, 0) ||
      !JS_DefineFunction(cx, global, "__mrtBorderBox", Global_mrtBorderBox, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtClientScroll", Global_mrtClientScroll, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtViewport", Global_mrtViewport, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtPrefersDark", Global_mrtPrefersDark, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtMediaMatches", Global_mrtMediaMatches, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtMediaText", Global_mrtMediaText, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtSetScreenSize", Global_mrtSetScreenSize, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtRootScroll", Global_mrtRootScroll, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtElementScroll", Global_mrtElementScroll, 3, 0) ||
      !JS_DefineFunction(cx, global, "__mrtScrollAdjustments", Global_mrtScrollAdjustments, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtRefresh", Global_mrtRefresh, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtEachWindow", Global_mrtEachWindow, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtResizeBoxes", Global_mrtResizeBoxes, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtIntersections", Global_mrtIntersections, 4, 0) ||
      !JS_DefineFunction(cx, global, "__mrtNodesFromPoint", Global_mrtNodesFromPoint, 4, 0) ||
      !JS_DefineFunction(cx, global, "__mrtRangeRects", Global_mrtRangeRects, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtInnerText", Global_mrtInnerText, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtLinkSheet", Global_mrtLinkSheet, 3, 0) ||
      !JS_DefineFunction(cx, global, "__mrtCssom", Global_mrtCssom, 4, 0) ||
      !JS_DefineFunction(cx, global, "__mrtDebuggerEval", Global_mrtDebuggerEval, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtFramePolicy", Global_mrtFramePolicy, 4, 0) ||
      !JS_DefineFunction(cx, global, "__mrtModuleScript", Global_mrtModuleScript, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtClassicScript", Global_mrtClassicScript, 6, 0) ||
      !JS_DefineFunction(cx, global, "__mrtScriptPosition", Global_mrtScriptPosition, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtScriptsBlocked", Global_mrtScriptsBlocked, 0, 0) ||
      !JS_DefineFunction(cx, global, "__mrtModuleImports", Global_mrtModuleImports, 4, 0) ||
      !JS_DefineFunction(cx, global, "__mrtModuleStats", Global_mrtModuleStats, 0, 0) ||
      !JS_DefineFunction(cx, global, "__mrtReplaceChildren", Global_mrtReplaceChildren, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtSessionStorage", Global_mrtSessionStorage, 4, 0) ||
      !JS_DefineFunction(cx, global, "__mrtWindows", Global_mrtWindows, 3, 0) ||
      !JS_DefineFunction(cx, global, "__mrtWithIncumbent", Global_mrtWithIncumbent, 3, 0) ||
      !JS_DefineFunction(cx, global, "__mrtReportException", Global_mrtReportException, 3, 0) ||
      !JS_DefineFunction(cx, global, "__mrtCallListener", Global_mrtCallListener, 5, 0) ||
      !JS_DefineFunction(cx, global, "__mrtInvoke", Global_mrtInvoke, 6, 0) ||
      !JS_DefineFunction(cx, global, "__mrtSetLegacyHook", Global_mrtSetLegacyHook, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtWorker", Global_mrtWorker, 6, 0) ||
      !JS_DefineFunction(cx, global, "__mrtBlobURL", Global_mrtBlobURL, 6, 0) ||
      !JS_DefineFunction(cx, global, "__mrtIntegrity", Global_mrtIntegrity, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtCompression", Global_mrtCompression, 4, 0) ||
      !JS_DefineFunction(cx, global, "__mrtEncode", Global_mrtEncode, 3, 0) ||
      !JS_DefineFunction(cx, global, "__mrtBtoa", Global_mrtBtoa, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtAtob", Global_mrtAtob, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtEncodeUTF8", Global_mrtEncodeUTF8, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtDecodeUTF8", Global_mrtDecodeUTF8, 3, 0) ||
      !JS_DefineFunction(cx, global, "__mrtURL", Global_mrtURL, 4, 0) ||
      !JS_DefineFunction(cx, global, "__mrtDocumentURL", Global_mrtDocumentURL, 4, 0) ||
      !JS_DefineFunction(cx, global, "__mrtImplements", Global_mrtImplements, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtRealmOf", Global_mrtRealmOf, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtFunctionName", Global_mrtFunctionName, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtGuard", Global_mrtGuard, 4, 0) ||
      !JS_DefineFunction(cx, global, "__mrtIsGuard", Global_mrtIsGuard, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtIsNativeFunction", Global_mrtIsNativeFunction, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtImmutablePrototype", Global_mrtImmutablePrototype, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtPiece", Global_mrtPiece, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtHTMLInterfaceMade", Global_mrtHTMLInterfaceMade, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtBindingsLoaded", Global_mrtBindingsLoaded, 0, 0) ||
      !JS_DefineFunction(cx, global, "__mrtInterfaceObject", Global_mrtInterfaceObject, 3, 0) ||
      !JS_DefineFunction(cx, global, "__mrtNativeInterface", Global_mrtNativeInterface, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtNodeMember", Global_mrtNodeMember, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtList", Global_mrtList, 0, 0) ||
      !JS_DefineFunction(cx, global, "__mrtNewSelection", Global_mrtNewSelection, 0, 0) ||
      !JS_DefineFunction(cx, global, "__mrtSerialize", Global_mrtSerialize, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtLazyInterfaceName", Global_mrtLazyInterfaceName, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtMakeDeclaration", Global_mrtMakeDeclaration, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtEventHandlers", Global_mrtEventHandlers, 3, 0) ||
      !JS_DefineFunction(cx, global, "__mrtReflect", Global_mrtReflect, 3, 0) ||
      !JS_DefineFunction(cx, global, "__mrtLazyMember", Global_mrtLazyMember, 5, 0) ||
      !JS_DefineFunction(cx, global, "__mrtCheckpointMade", Global_mrtCheckpointMade, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtValidity", Global_mrtValidity, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtLegacyFactory", Global_mrtLegacyFactory, 3, 0) ||
      !DefineAbortAdapters(cx, global) || !DefineEventAdapters(cx, global)) {
    return false;
  }
  if (!DefineBindingProbe(cx, global)) return false;
  // window.postMessage, which bridge.js puts in place: named "postMessage", the name its native form
  // shows (Function.prototype.toString, GAPS B148)
  JSFunction* postMessage = JS_NewFunction(cx, Global_mrtPostMessage, 1, 0, "postMessage");
  JS::RootedValue postMessageValue(cx, postMessage ? JS::ObjectValue(*JS_GetFunctionObject(postMessage)) : JS::UndefinedValue());
  if (!postMessage || !JS_DefineProperty(cx, global, "__mrtPostMessage", postMessageValue, 0)) return false;
  // window.getComputedStyle (native_style.h), which prelude.js puts in place
  JSFunction* computedStyle = JS_NewFunction(cx, Window_getComputedStyle, 1, 0, "getComputedStyle");
  JS::RootedValue computedStyleValue(cx, computedStyle ? JS::ObjectValue(*JS_GetFunctionObject(computedStyle)) : JS::UndefinedValue());
  if (!computedStyle || !JS_DefineProperty(cx, global, "__mrtGetComputedStyle", computedStyleValue, 0)) return false;
  // the window is a Window: its prototype chain is Window.prototype, EventTarget.prototype (bridge.js
  // puts the named properties object, WindowProperties, between them)
  JS::RootedObject windowProto(cx, &JS::GetReservedSlot(global, SLOT_WINDOW).toObject());
  if (!JS_SetPrototype(cx, global, windowProto)) return false;
  // window.customElements: the document's one registry
  JS::RootedObject registryProto(cx, &JS::GetReservedSlot(global, SLOT_CUSTOM_ELEMENT_REGISTRY).toObject());
  JS::RootedObject registry(cx, JS_NewObjectWithGivenProto(cx, &kCustomElementRegistryClass, registryProto));
  if (!registry || !JS_DefineProperty(cx, global, "customElements", registry, JSPROP_ENUMERATE)) return false;
  JS::RootedObject console(cx, JS_NewPlainObject(cx));
  if (!console || !JS_DefineFunctions(cx, console, kConsoleFns) ||
      !JS_DefineProperty(cx, global, "console", console, 0)) {
    return false;
  }
  // (a frame's window and self are its WindowProxy)
  JS::RootedValue self(cx, JS::ObjectValue(*js::ToWindowProxyIfWindow(global)));
  return DefineUnforgeableGetter(cx, global, "document", Window_getDocument) &&
         DefineUnforgeableGetter(cx, global, "window", Window_getWindow) &&
         JS_DefineProperty(cx, global, "self", self, JSPROP_ENUMERATE);
}

// ---- the C interface ----

// ---- The page's global, as Gecko makes an inner window's (nsGlobalWindowOuter.cpp) ----
//
// A global's principal is its document's origin. Gecko also keeps it on the compartment
// (xpc::CompartmentPrivate), which is how SelectZone finds a same-origin compartment to reuse.
// Content principals only: the mini runtime has no system or add-on code.

struct MrtPrincipals final : JSPrincipals {
  std::string origin;
  // HTML's origin domain: the host document.domain set, empty while it is null (Gecko's
  // ContentPrincipal::mDomain). Only the access checks look at it (SameOriginDomain).
  std::string domain;
  explicit MrtPrincipals(std::string aOrigin) : origin(std::move(aOrigin)) {}
  // Principals are written only by structured clone of a SavedFrame, which the bridge never does.
  bool write(JSContext*, JSStructuredCloneWriter*) override { return false; }
  bool isSystemPrincipal() override { return false; }
  bool isAddonPrincipal() override { return false; }
  // An opaque origin ("null") is unique: it is the same as itself only.
  bool Equals(const MrtPrincipals* aOther) const {
    return this == aOther || (origin != "null" && origin == aOther->origin);
  }
  // HTML's "same origin-domain" (Gecko's SubsumesConsideringDomain for content principals): when
  // both set document.domain, the same scheme and domain; when one did, never; else the same origin.
  bool EqualsConsideringDomain(const MrtPrincipals* aOther) const {
    if (this == aOther) return true;
    if (origin == "null" || aOther->origin == "null") return false;
    if (domain.empty() != aOther->domain.empty()) return false;
    if (domain.empty()) return origin == aOther->origin;
    return domain == aOther->domain && origin.substr(0, origin.find(':')) == aOther->origin.substr(0, aOther->origin.find(':'));
  }
};

// A window's principal (its realm's)
static MrtPrincipals* PrincipalOf(JSObject* aGlobal) {
  return static_cast<MrtPrincipals*>(JS::GetRealmPrincipals(JS::GetObjectRealmOrNull(aGlobal)));
}

NATIVE(Global_mrtCheckpointServicesOrigin) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!mrt_checkpoint_services_allowed(tJs->host)) {
    args.rval().setNull();
    return true;
  }
  MrtPrincipals* principal = PrincipalOf(JS::CurrentGlobalOrNull(cx));
  if (!principal) {
    args.rval().setNull();
    return true;
  }
  return NewString(cx, principal->origin.data(), principal->origin.size(), args.rval());
}

// Whether one window may reach into another's: their origins are the same origin-domain (HTML's
// check for a WindowProxy, a Location, contentDocument and frameElement), so document.domain counts.
static bool SameOriginGlobals(JSObject* aFirst, JSObject* aSecond) {
  if (aFirst == aSecond) return true;
  MrtPrincipals* a = PrincipalOf(aFirst);
  MrtPrincipals* b = PrincipalOf(aSecond);
  return a && b && a->EqualsConsideringDomain(b);
}

// Window `aTarget` as the current window sees it: itself when they are of the same origin, else the
// current window's cross-origin view of it (bridge.js's __mrt.crossOriginView, Gecko's cross-origin
// WindowProxy). Windows of one site share this runtime (SPEC decision 19) but not an origin; the
// engine's wrappers between their compartments let everything through, so the view is ours.
static bool ViewOfWindow(JSContext* cx, JSObject* aTarget, JS::MutableHandleValue rval) {
  if (!aTarget) {
    rval.setNull();
    return true;
  }
  JS::RootedObject current(cx, JS::CurrentGlobalOrNull(cx));
  rval.setObject(*js::ToWindowProxyIfWindow(aTarget));
  if (!JS_WrapValue(cx, rval)) return false;
  if (!current || SameOriginGlobals(current, aTarget)) return true;
  JS::RootedValue mrt(cx), fn(cx);
  if (!JS_GetProperty(cx, current, "__mrt", &mrt) || !mrt.isObject()) return true;
  JS::RootedObject mrtObj(cx, &mrt.toObject());
  if (!JS_GetProperty(cx, mrtObj, "crossOriginView", &fn) || !fn.isObject()) return true;
  JS::RootedValue target(cx, rval);
  return JS_CallFunctionValue(cx, mrtObj, fn, JS::HandleValueArray(target), rval);
}

// Window `aGlobal`, where a walk up the current window's frames ends, as the current window sees
// it. A window with no frame here, whose embedder is in another runtime (a frame runtime's first
// window, a root window), answers with that embedder's proxy, the object its own parent and top give
// (bridge.js's __mrt.embedderWindow): every window under it reaches one top, as in Gecko, where a
// nested window's top is its parent's parent (B376, task ff3fd). Any other window: ViewOfWindow.
static bool ViewOfWalkEnd(JSContext* cx, JSObject* aGlobal, JS::MutableHandleValue rval) {
  if (!aGlobal) return ViewOfWindow(cx, aGlobal, rval);
  JS::RootedObject g(cx, aGlobal);
  JS::RootedValue embedder(cx);
  {
    JSAutoRealm ar(cx, g);
    JS::RootedValue mrt(cx), fn(cx);
    if (!JS_GetProperty(cx, g, "__mrt", &mrt)) return false;
    if (mrt.isObject()) {
      JS::RootedObject mrtObj(cx, &mrt.toObject());
      if (!JS_GetProperty(cx, mrtObj, "embedderWindow", &fn)) return false;
      if (fn.isObject() && !JS_CallFunctionValue(cx, mrtObj, fn, JS::HandleValueArray::empty(), &embedder)) return false;
    }
  }
  if (!embedder.isObject()) return ViewOfWindow(cx, aGlobal, rval);
  rval.set(embedder);
  return JS_WrapValue(cx, rval);
}

static void DestroyPrincipals(JSPrincipals* aPrincipals) { delete static_cast<MrtPrincipals*>(aPrincipals); }

// The JS engine's same-origin check (Gecko's nsJSPrincipals::Subsumes for content principals:
// equal origins; document.domain does not count here, only in SameOriginGlobals).
static bool Subsumes(JSPrincipals* aFirst, JSPrincipals* aSecond) {
  if (!aFirst || !aSecond) return aFirst == aSecond;
  return static_cast<MrtPrincipals*>(aFirst)->Equals(static_cast<MrtPrincipals*>(aSecond));
}

// The current global's __mrt.trustedTypes (prelude.js), or false (the prelude has not run yet).
static bool TrustedTypesOf(JSContext* cx, JS::MutableHandleObject aOut) {
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  JS::RootedValue mrt(cx), tt(cx);
  if (!global || !JS_GetProperty(cx, global, "__mrt", &mrt) || !mrt.isObject()) return false;
  JS::RootedObject mrtObj(cx, &mrt.toObject());
  if (!JS_GetProperty(cx, mrtObj, "trustedTypes", &tt) || !tt.isObject()) return false;
  aOut.set(&tt.toObject());
  return true;
}

// Trusted Types' eval hooks, as Gecko's (nsJSEnvironment's and RuntimeService's JSSecurityCallbacks).
// TrustedTypeUtils::HostGetCodeForEval: eval of a TrustedScript compiles its string.
static bool CodeForEvalGets(JSContext* cx, JS::HandleObject aCode, JS::MutableHandle<JSString*> aOutCode) {
  aOutCode.set(nullptr);
  JS::RootedObject tt(cx);
  if (!TrustedTypesOf(cx, &tt)) {
    JS_ClearPendingException(cx);
    return true;
  }
  JS::RootedValue arg(cx, JS::ObjectValue(*aCode)), rval(cx);
  if (!JS_CallFunctionName(cx, tt, "scriptData", JS::HandleValueArray(arg), &rval)) return false;
  if (rval.isString()) aOutCode.set(rval.toString());
  return true;
}
// AreArgumentsTrustedForEnsureCSPDoesNotBlockStringCompilation: whether eval or the Function
// constructor may compile a string, under the document's require-trusted-types-for (prelude.js's
// evalAllowed). The engine throws the EvalError when it may not.
static bool ContentSecurityPolicyAllows(JSContext* cx, JS::RuntimeCode aKind, JS::Handle<JSString*> aCodeString,
                                        JS::CompilationType aCompilationType,
                                        JS::Handle<JS::StackGCVector<JSString*>> aParameterStrings,
                                        JS::Handle<JSString*> aBodyString,
                                        JS::Handle<JS::StackGCVector<JS::Value>> aParameterArgs,
                                        JS::Handle<JS::Value> aBodyArg, bool* aOutCanCompileStrings) {
  *aOutCanCompileStrings = true;
  if (aKind != JS::RuntimeCode::JS || aCompilationType == JS::CompilationType::Undefined) return true;
  JS::RootedObject tt(cx);
  if (!TrustedTypesOf(cx, &tt)) {
    JS_ClearPendingException(cx);
    return true;
  }
  JS::RootedValueArray<6> args(cx);
  args[0].setString(aCodeString);
  args[1].setBoolean(aCompilationType == JS::CompilationType::Function);
  if (aBodyString) args[2].setString(aBodyString);
  else args[2].setNull();
  args[3].set(aBodyArg);
  JS::RootedValueVector strings(cx), values(cx);
  for (size_t i = 0; i < aParameterStrings.length(); i++) {
    if (!strings.append(JS::StringValue(aParameterStrings[i]))) return false;
  }
  for (size_t i = 0; i < aParameterArgs.length(); i++) {
    if (!values.append(aParameterArgs[i])) return false;
  }
  JSObject* stringArray = JS::NewArrayObject(cx, strings);
  if (!stringArray) return false;
  args[4].setObject(*stringArray);
  JSObject* valueArray = JS::NewArrayObject(cx, values);
  if (!valueArray) return false;
  args[5].setObject(*valueArray);
  JS::RootedValue rval(cx);
  if (!JS_CallFunctionName(cx, tt, "evalAllowed", args, &rval)) return false;
  *aOutCanCompileStrings = JS::ToBoolean(rval);
  return true;
}

static const JSSecurityCallbacks kSecurityCallbacks = {ContentSecurityPolicyAllows, CodeForEvalGets, Subsumes};

static void DestroyCompartment(JS::GCContext*, JS::Compartment* aCompartment) {
  if (auto* principal = static_cast<MrtPrincipals*>(JS_GetCompartmentPrivate(aCompartment))) {
    JS_SetCompartmentPrivate(aCompartment, nullptr);
    if (--principal->refcount == 0) DestroyPrincipals(principal);
  }
}

struct CompartmentFinderState {
  explicit CompartmentFinderState(MrtPrincipals* aPrincipal) : principal(aPrincipal), compartment(nullptr) {}

  // Input: we look for a compartment which is same-origin with the given principal.
  MrtPrincipals* principal;

  // Output: We set this member if we find a compartment.
  JS::Compartment* compartment;
};

static JS::CompartmentIterResult FindSameOriginCompartment(JSContext* aCx, void* aData,
                                                           JS::Compartment* aCompartment) {
  auto* data = static_cast<CompartmentFinderState*>(aData);

  // If this compartment is not safe to share across globals, don't do anything with it; in
  // particular we should not be getting its private data, because it may be in the middle of
  // being collected.
  if (!js::IsSharableCompartment(aCompartment)) {
    return JS::CompartmentIterResult::KeepGoing;
  }

  auto* compartmentPrincipal = static_cast<MrtPrincipals*>(JS_GetCompartmentPrivate(aCompartment));
  if (!compartmentPrincipal || !compartmentPrincipal->Equals(data->principal)) {
    // Can't reuse this one, keep going.
    return JS::CompartmentIterResult::KeepGoing;
  }

  // We have a winner!
  data->compartment = aCompartment;
  return JS::CompartmentIterResult::Stop;
}

// Gecko's SelectZone. `aAncestor` is the in-process ancestor window highest in the hierarchy (the
// top-level page's global for a frame), null for a top-level load.
static JS::RealmCreationOptions& SelectZone(JSContext* aCx, MrtPrincipals* aPrincipal, JS::HandleObject aAncestor,
                                            JS::RealmCreationOptions& aOptions) {
  if (!aAncestor) {
    // We're a toplevel load.  Use a new zone.  This way, when we do zone-based compartment
    // sharing we won't share compartments across navigations.
    return aOptions.setNewCompartmentAndZone();
  }

  // If we have an ancestor window, use its zone.
  JS::Zone* zone = JS::GetObjectZone(aAncestor);
  // Now try to find an existing compartment that's same-origin with our principal.
  CompartmentFinderState data(aPrincipal);
  JS_IterateCompartmentsInZone(aCx, zone, &data, FindSameOriginCompartment);
  if (data.compartment) {
    return aOptions.setExistingCompartment(data.compartment);
  }
  return aOptions.setNewCompartmentInExistingZone(aAncestor);
}

// Whether `fun` was compiled from the runtime's own scripts, prelude.js or bridge.js (a window's,
// a frame's or a worker's copy). Code a page hands to eval or Function has another filename ("...
// line N > eval"), so it never counts. A lazy function is compiled here to read its script.
static bool IsRuntimeFunction(JSContext* cx, JS::HandleFunction fun) {
  JSScript* script = JS_GetFunctionScript(cx, fun);
  const char* filename = script ? JS_GetScriptFilename(script) : nullptr;
  return filename && (strcmp(filename, "prelude.js") == 0 || strcmp(filename, "bridge.js") == 0);
}

// Function.prototype.toString of every realm (ECMAScript #sec-function.prototype.tostring, GAPS B148).
// The platform's functions the runtime writes in JS are built-ins to the page, as Gecko's natives
// are: for those it returns the NativeFunction form in SpiderMonkey's spelling (js::FunctionToString),
// "function <name>() {\n    [native code]\n}", or "function() {...}" with no name.
//
// The name is the function's own `name` value (the runtime sets it to the interface member's
// name, which its wrappers' own names do not always match), a leading "get " or "set " taken off as
// the engine does for a native accessor. Any other `this` goes to the engine's own toString, kept in
// reserved slot 0, so page functions keep their source and errors are the engine's. A
// cross-compartment wrapper of a function (another window's) is looked through, as the engine's does.
static bool FunctionPrototype_toString(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (args.thisv().isObject()) {
    JS::RootedObject obj(cx, &args.thisv().toObject());
    if (js::IsCrossCompartmentWrapper(obj)) obj = js::CheckedUnwrapStatic(obj);
    if (obj && JS_ObjectIsFunction(obj)) {
      std::string name;
      bool runtime;
      {
        JSAutoRealm ar(cx, obj);
        JS::RootedFunction fun(cx, JS_GetObjectFunction(obj));
        runtime = IsRuntimeFunction(cx, fun);
        if (runtime) {
          JS::Rooted<mozilla::Maybe<JS::PropertyDescriptor>> desc(cx);
          if (!JS_GetOwnPropertyDescriptor(cx, obj, "name", &desc)) return false;
          JS::RootedString str(cx, desc.isSome() && desc->isDataDescriptor() && desc->value().isString()
                                       ? desc->value().toString()
                                       : nullptr);
          if (!str && !JS_GetFunctionId(cx, fun, &str)) return false;
          if (str) {
            JS::UniqueChars utf8 = JS_EncodeStringToUTF8(cx, str);
            if (!utf8) return false;
            name = utf8.get();
          }
        }
      }
      if (runtime) {
        if (name.compare(0, 4, "get ") == 0 || name.compare(0, 4, "set ") == 0) name.erase(0, 4);
        std::string text = "function" + (name.empty() ? "" : " " + name) + "() {\n    [native code]\n}";
        JSString* str = JS_NewStringCopyUTF8N(cx, JS::UTF8Chars(text.data(), text.size()));
        if (!str) return false;
        args.rval().setString(str);
        return true;
      }
    }
  }
  JS::RootedValue original(cx, js::GetFunctionNativeReserved(&args.callee(), 0));
  return JS::Call(cx, args.thisv(), original, JS::HandleValueArray::empty(), args.rval());
}

// Puts FunctionPrototype_toString in place of the engine's Function.prototype.toString in `global`'s
// realm, with the same name, length and attributes (writable, configurable, not enumerable).
static bool DefineFunctionToString(JSContext* cx, JS::HandleObject global) {
  JSAutoRealm ar(cx, global);
  JS::RootedObject proto(cx, JS::GetRealmFunctionPrototype(cx));
  JS::RootedValue original(cx);
  if (!proto || !JS_GetProperty(cx, proto, "toString", &original)) return false;
  JSFunction* fun = js::NewFunctionWithReserved(cx, FunctionPrototype_toString, 0, 0, "toString");
  if (!fun) return false;
  js::SetFunctionNativeReserved(JS_GetFunctionObject(fun), 0, original);
  JS::RootedValue value(cx, JS::ObjectValue(*JS_GetFunctionObject(fun)));
  return JS_DefineProperty(cx, proto, "toString", value, 0);
}

// A page's global with the options Gecko's CreateNativeGlobalForInner gives a content window:
// the zone from SelectZone, the SharedArrayBuffer constructor only when the page is cross-origin
// isolated (bug 1624266), the prefable options, and xpc::InitGlobalObjectOptions for a content principal (the secure
// context; no resist-fingerprinting time zone, locale or fdlibm overrides, as in a default
// profile). The principal is put on a new compartment, as xpc::CompartmentPrivate holds it.
static JSObject* CreateNativeGlobal(JSContext* aCx, const MrtGlobalOptions* aGlobal, JS::HandleObject aAncestor,
                                    const JSClass* aClass = &kGlobalClass) {
  auto* principal = new MrtPrincipals(std::string(aGlobal->origin, aGlobal->origin_len));
  JS::RealmOptions options;
  JS::RealmCreationOptions& creationOptions = options.creationOptions();
  SelectZone(aCx, principal, aAncestor, creationOptions);
  creationOptions.setDefineSharedArrayBufferConstructor(aGlobal->cross_origin_isolated != 0);
  // xpc::SetPrefableRealmOptions, which every window global gets when it is wrapped
  // (XPCWrappedNative.cpp), with the prefs at their defaults: javascript.options.shared_memory,
  // browser.tabs.remote.useCrossOriginOpenerPolicy and useCrossOriginEmbedderPolicy all true
  creationOptions.setSharedMemoryAndAtomicsEnabled(true).setCoopAndCoepEnabled(true);
  creationOptions.setSecureContext(aGlobal->secure_context != 0);
  JS_HoldPrincipals(principal);
  JS::RootedObject global(aCx, JS_NewGlobalObject(aCx, aClass, principal, JS::FireOnNewGlobalHook, options));
  if (global) {
    JS::Compartment* compartment = JS::GetCompartment(global);
    if (!JS_GetCompartmentPrivate(compartment)) {
      JS_HoldPrincipals(principal);
      JS_SetCompartmentPrivate(compartment, principal);
    }
    if (!DefineFunctionToString(aCx, global)) global = nullptr;
  }
  JS_DropPrincipals(aCx, principal);
  return global;
}

// isSecureContext and crossOriginIsolated, as the window answers them, from the realm's options.
static bool DefineWindowSecurityProperties(JSContext* aCx, JS::HandleObject aGlobal, bool aCrossOriginIsolated) {
  JS::Realm* realm = JS::GetObjectRealmOrNull(aGlobal);
  JS::RootedValue secure(aCx, JS::BooleanValue(JS::GetIsSecureContext(realm)));
  JS::RootedValue isolated(aCx, JS::BooleanValue(aCrossOriginIsolated));
  return JS_DefineProperty(aCx, aGlobal, "isSecureContext", secure, JSPROP_ENUMERATE) &&
         JS_DefineProperty(aCx, aGlobal, "crossOriginIsolated", isolated, JSPROP_ENUMERATE);
}

// The Response a WebAssembly.compileStreaming or instantiateStreaming call resolved to, handed to
// the engine's compiler (FetchUtil::StreamResponseToJS, the JS::InitConsumeStreamCallback hook).
//
// bridge.js's __mrt.wasmStreamBody makes Gecko's checks in its order and answers with the failed
// check's name, or with [bytes, url, SourceMap header or null]; a failed check is the same
// JSMSG_WASM_* TypeError Gecko reports. The bytes go to the consumer at once, before this returns:
// the engine registered its compile task before calling here, and with the internal job queue
// every js::RunJobs blocks the thread (OffThreadPromiseRuntimeState::internalDrain) until a
// registered task has dispatched, so a body fed from a later promise reaction would never arrive.
// A fetch Response holds its bytes already; one made from a ReadableStream is refused ("stream").
static bool ConsumeStream(JSContext* cx, JS::HandleObject aObj, JS::MimeType, JS::StreamConsumer* aConsumer) {
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  JS::RootedValue mrt(cx), fn(cx), rval(cx);
  if (!global || !JS_GetProperty(cx, global, "__mrt", &mrt) || !mrt.isObject()) {
    JS_ClearPendingException(cx);
    JS_ReportErrorNumberASCII(cx, js::GetErrorMessage, nullptr, JSMSG_WASM_ERROR_CONSUMING_RESPONSE);
    return false;
  }
  JS::RootedObject mrtObj(cx, &mrt.toObject());
  JS::RootedValueArray<1> args(cx);
  args[0].setObject(*aObj);
  if (!JS_WrapValue(cx, args[0]) || !JS_GetProperty(cx, mrtObj, "wasmStreamBody", &fn) ||
      !JS_CallFunctionValue(cx, mrtObj, fn, args, &rval)) {
    return false;
  }
  if (rval.isString()) {
    std::string check;
    if (!ArgUTF8(cx, rval, check)) return false;
    unsigned number = check == "value"  ? JSMSG_WASM_BAD_RESPONSE_VALUE
                      : check == "cors" ? JSMSG_WASM_BAD_RESPONSE_CORS_SAME_ORIGIN
                      : check == "status" ? JSMSG_WASM_BAD_RESPONSE_STATUS
                      : check == "used"   ? JSMSG_WASM_RESPONSE_ALREADY_CONSUMED
                                          : JSMSG_WASM_ERROR_CONSUMING_RESPONSE;
    JS_ReportErrorNumberASCII(cx, js::GetErrorMessage, nullptr, number);
    return false;
  }
  bool isArray = false;
  if (!rval.isObject() || !JS::IsArrayObject(cx, rval, &isArray) || !isArray) {
    JS_ReportErrorNumberASCII(cx, js::GetErrorMessage, nullptr, JSMSG_WASM_ERROR_CONSUMING_RESPONSE);
    return false;
  }
  JS::RootedObject answer(cx, &rval.toObject());
  JS::RootedValue first(cx), url(cx), sourceMap(cx);
  if (!JS_GetElement(cx, answer, 0, &first) || !JS_GetElement(cx, answer, 1, &url) ||
      !JS_GetElement(cx, answer, 2, &sourceMap)) {
    return false;
  }
  // ["mime", the lowercased Content-Type]
  if (first.isString()) {
    std::string mime;
    if (!ArgUTF8(cx, url, mime)) return false;
    JS_ReportErrorNumberUTF8(cx, js::GetErrorMessage, nullptr, JSMSG_WASM_BAD_RESPONSE_MIME_TYPE, mime.c_str(),
                             "application/wasm");
    return false;
  }
  std::string urlText, sourceMapText;
  if (!ArgUTF8(cx, url, urlText)) return false;
  if (!sourceMap.isNullOrUndefined() && !ArgUTF8(cx, sourceMap, sourceMapText)) return false;
  // a copy: no GC may move the array's data while the engine reads it
  std::vector<uint8_t> bytes;
  if (!CopyUint8Array(first, bytes)) {
    JS_ReportErrorNumberASCII(cx, js::GetErrorMessage, nullptr, JSMSG_WASM_ERROR_CONSUMING_RESPONSE);
    return false;
  }
  aConsumer->noteResponseURLs(urlText.c_str(), sourceMap.isNullOrUndefined() ? nullptr : sourceMapText.c_str());
  // a false return: the consumer failed (out of memory) and has rejected and destroyed itself
  if (!bytes.empty() && !aConsumer->consumeChunk(bytes.data(), bytes.size())) return true;
  aConsumer->streamEnd();
  return true;
}

// A stream error's exception (FetchUtil::ReportJSStreamError): Gecko makes every one an AbortError.
// ConsumeStream never ends a stream with an error, so only the engine's own codes come here.
static void ReportStreamError(JSContext* cx, size_t) {
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  JS::RootedValue ctor(cx), exn(cx);
  JS::RootedValueArray<2> args(cx);
  JSString* message = JS_NewStringCopyZ(cx, "The operation was aborted. ");
  JSString* name = message ? JS_NewStringCopyZ(cx, "AbortError") : nullptr;
  if (!global || !name || !JS_GetProperty(cx, global, "DOMException", &ctor)) return;
  args[0].setString(message);
  args[1].setString(name);
  JS::RootedObject obj(cx);
  if (!JS::Construct(cx, ctor, args, &obj)) return;
  exn.setObject(*obj);
  JS_SetPendingException(cx, exn);
}

// Whether JS_Init ran: a process that made no page (a checkpoint restore that rejected its image
// before making one) has no engine to shut down, and JS_ShutDown would crash.
static std::atomic<bool> sEngineStarted{false};

MrtJs* mrt_js_new(void* host, const MrtGlobalOptions* page) {
  // once per process, from whichever thread comes first (a function-local static is thread-safe)
  static const bool sInitialized = JS_Init();
  if (!sInitialized) return nullptr;
  sEngineStarted.store(true);
  auto js = std::make_unique<MrtJs>();
  js->host = host;
  js->cx = JS_NewContext(JS::DefaultHeapMaxBytes);
  // the shell's job queue, so that promise reactions run (after each script, as a microtask
  // checkpoint does after a script element)
  if (!js->cx || !js::UseInternalJobQueues(js->cx) || !JS::InitSelfHostedCode(js->cx)) return nullptr;
  tJs = js.get();
  JSContext* cx = js->cx;
  // XPCJSRuntime::Initialize: no cap on the GC heap (0xffffffff is infinity for uint32_t
  // parameters). With JS::DefaultHeapMaxBytes (32 MB) YouTube's watch page ran out of memory at a
  // 38 MB heap, where Firefox's window holds 84 MB.
  JS_SetGCParameter(cx, JSGC_MAX_BYTES, 0xffffffff);
  JS::SetPromiseRejectionTrackerCallback(cx, RejectionTracker, nullptr);
  JS_InitDestroyPrincipalsCallback(cx, DestroyPrincipals);
  JS_SetSecurityCallbacks(cx, &kSecurityCallbacks);
  // WebAssembly.compileStreaming and instantiateStreaming (Gecko's InitWasmStreaming callbacks)
  JS::InitConsumeStreamCallback(cx, ConsumeStream, ReportStreamError);
  JS_SetDestroyCompartmentCallback(cx, DestroyCompartment);
  // ModuleLoaderBase::EnsureModuleHooksInitialized, and the preparer the engine reports through
  JS::SetModuleLoadHook(JS_GetRuntime(cx), HostLoadImportedModule);
  JS::SetModuleMetadataHook(JS_GetRuntime(cx), HostPopulateImportMeta);
  JS::SetScriptPrivateReferenceHooks(JS_GetRuntime(cx), HostAddRefScriptFetchInfo, HostReleaseScriptFetchInfo);
  js::SetScriptEnvironmentPreparer(cx, &sEnvironmentPreparer);
  js::SetWindowProxyClass(cx, &kWindowProxyClass);
  JS::RootedObject global(cx, CreateNativeGlobal(cx, page, nullptr));
  if (!global) return nullptr;
  js->global = std::make_unique<JS::PersistentRootedObject>(cx, global);
  JS_AddExtraGCRootsTracer(cx, TracePreserved, js.get());
  JS_AddWeakPointerZonesCallback(cx, SweepCache, js.get());
  JS::EnterRealm(cx, global);
  if (!InitGlobal(cx, global) || !DefineWindowSecurityProperties(cx, global, page->cross_origin_isolated != 0)) {
    fprintf(stderr, "mrt-js: setting up the global failed\n");
    return nullptr;
  }
  WatchSlowScripts(js.get());
  return js.release();
}

void mrt_js_free(MrtJs* js) {
  UnwatchSlowScripts(js);
  JSContext* cx = js->cx;
  JS::LeaveRealm(cx, nullptr);
  JS_RemoveExtraGCRootsTracer(cx, TracePreserved, js);
  JS_RemoveWeakPointerZonesCallback(cx, SweepCache);
  js->frames.clear();
  js->uncaught.clear();
  js->aboutToBeNotified.clear();
  js->rejectionHandled.clear();
  js->notifyBatches.clear();
  js->handledBatches.clear();
  js->exceptionStates.reset();
  js->eventTrustedGetters.reset();
  js->implementations.reset();
  js->lists.clear();
  js->listenersKey.reset();
  js->incumbents.reset();
  js->global.reset();
  js->cache.clear();
  js->ce = CustomElements();  // its JS::Heap pointers, while the context is alive
  js->modules = ModuleLoader();
  // the reflectors forget their observers, which the last GC would otherwise trace after they are freed
  for (auto& o : js->mo.mObservers) {
    if (JSObject* reflector = o->mReflector.unbarrieredGet()) JS::SetReservedSlot(reflector, 0, JS::UndefinedValue());
  }
  js->mo = MutationObservers();
  JS_DestroyContext(cx);
  if (tJs == js) tJs = nullptr;
  delete js;
}

int32_t mrt_js_new_frame_global(MrtJs* js, const MrtGlobalOptions* frame) {
  JSContext* cx = js->cx;
  JS::RootedObject global(cx, CreateNativeGlobal(cx, frame, *js->global));
  if (!global) return -1;
  js->frames.push_back(std::make_unique<JS::PersistentRootedObject>(cx, global));
  return int32_t(js->frames.size() - 1);
}

int32_t mrt_js_frame_global_relation(MrtJs* js, int32_t i) {
  if (i < 0 || size_t(i) >= js->frames.size()) return -1;
  JSObject* frame = *js->frames[i];
  JSObject* page = *js->global;
  int32_t r = 0;
  if (JS::GetObjectZone(frame) == JS::GetObjectZone(page)) r |= 1;
  if (JS::GetCompartment(frame) == JS::GetCompartment(page)) r |= 2;
  if (JS::GetIsSecureContext(JS::GetObjectRealmOrNull(frame))) r |= 4;
  for (size_t k = 0; k < size_t(i); k++)
    if (JS::GetCompartment(*js->frames[k]) == JS::GetCompartment(frame)) r |= 8;
  return r;
}

// ---- Dedicated workers (DESIGN, "Workers: the build plan", W1) ----
//
// A worker runs on a thread of its own with a JS context of its own (Gecko's WorkerThread and
// WorkerJSContext), its global a DedicatedWorkerGlobalScope: EventTarget, then WorkerGlobalScope, then
// DedicatedWorkerGlobalScope, with no node interfaces and no document. The Rust side (worker.rs) runs
// the thread; prelude.js and bridge.js run in the global with what is [Exposed=Window] only left out
// (they test __mrtWorkerScope), and bridge.js's worker section puts each member where Firefox has it.

static const JSClass kWorkerGlobalClass = {"DedicatedWorkerGlobalScope",
                                           JSCLASS_GLOBAL_FLAGS_WITH_SLOTS(SLOT_COUNT - JSCLASS_GLOBAL_SLOT_COUNT),
                                           &JS::DefaultGlobalClassOps};
// a shared worker's (GAPS B85): SharedWorkerGlobalScope in place of DedicatedWorkerGlobalScope
static const JSClass kSharedWorkerGlobalClass = {"SharedWorkerGlobalScope",
                                                 JSCLASS_GLOBAL_FLAGS_WITH_SLOTS(SLOT_COUNT - JSCLASS_GLOBAL_SLOT_COUNT),
                                                 &JS::DefaultGlobalClassOps};

static bool IsWorkerGlobalObject(JSObject* obj) {
  const JSClass* clasp = JS::GetClass(obj);
  return clasp == &kWorkerGlobalClass || clasp == &kSharedWorkerGlobalClass;
}

// The process's blob: URLs (Gecko's BlobURLProtocolHandler gDataTable): one table for the page's and
// the workers' threads, behind a mutex, as Gecko's sMutex. An entry keeps a copy of the Blob's bytes
// (Gecko keeps a reference to its BlobImpl; here a Blob's bytes live in one thread's JS heap), its
// type, a File's name and lastModified, the origin that made it and, for a worker's URL, the worker's
// tag, so the worker's end revokes it (WorkerGlobalScope::UnregisterHostObjectURI). A revoked entry is found only by a load that
// parsed the URL before the revoke (GetDataEntry's aAlsoIfRevoked), for RELEASING_TIMER (5 s) on the
// virtual clock; then it is dropped, at the table's next change.
struct BlobURLEntry {
  std::vector<uint8_t> bytes;
  std::string type, origin, owner;
  double revokedAt = -1;
  // a File's (BlobImpl::IsFile)
  bool isFile = false;
  std::string name;
  double lastModified = 0;
};
static std::mutex sBlobURLMutex;
static std::unordered_map<std::string, BlobURLEntry> sBlobURLs;
static constexpr double kBlobURLReleasingMs = 5000;

static bool HasBlobURLs() {
  std::lock_guard<std::mutex> lock(sBlobURLMutex);
  return !sBlobURLs.empty();
}

// GetDataInfo: the URL without its fragment
static std::string BlobURLKey(const std::string& url) { return url.substr(0, url.find('#')); }

// ReleasingTimerHolder::Notify for every entry revoked more than RELEASING_TIMER ago
static void ReleaseRevokedBlobURLs(double now) {
  for (auto it = sBlobURLs.begin(); it != sBlobURLs.end();) {
    if (it->second.revokedAt >= 0 && now - it->second.revokedAt >= kBlobURLReleasingMs) it = sBlobURLs.erase(it);
    else ++it;
  }
}

// __mrtBlobURL(op, ...): bridge.js's URL.createObjectURL and revokeObjectURL, and the loads of blob:
// URLs (fetch, XHR, worker scripts, importScripts, modules):
//   0 (url, bytes, type, origin, owner, now, name, lastModified): add an entry (AddDataEntry); `bytes` a
//     Uint8Array, `name` a File's, undefined for a Blob
//   1 (url, origin, now): revoke it, when `origin` made it (RemoveDataEntry); whether it did
//   2 (url, origin, alsoIfRevoked, now): [bytes, type] for a load from `origin`, with a File's name and
//     lastModified after them, or null (GetDataEntry)
//   3 (url): whether it is there and not revoked (CreateNewURI's revoked flag, taken when parsed)
//   4 (owner, now): revoke every entry of a worker that ended
//   5 (): the bytes the table holds
NATIVE(Global_mrtBlobURL) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  int32_t op = args.get(0).isInt32() ? args.get(0).toInt32() : -1;
  std::string url;
  if (op >= 0 && op <= 4 && !ArgUTF8(cx, args.get(1), url)) return false;
  auto number = [&](unsigned i) { return args.get(i).isNumber() ? args.get(i).toNumber() : 0; };
  switch (op) {
    case 0: {
      std::string type, origin, owner;
      if (!ArgUTF8(cx, args.get(3), type) || !ArgUTF8(cx, args.get(4), origin) || !ArgUTF8(cx, args.get(5), owner)) return false;
      BlobURLEntry entry{{}, type, origin, owner};
      entry.isFile = args.get(7).isString();
      if (entry.isFile && !ArgUTF8(cx, args.get(7), entry.name)) return false;
      entry.lastModified = number(8);
      {
        JS::AutoCheckCannotGC nogc;
        JSObject* array = JS::Uint8Array::unwrap(args.get(2).isObject() ? &args.get(2).toObject() : nullptr).asObject();
        if (!array) {
          JS_ReportErrorASCII(cx, "__mrtBlobURL: bytes must be a Uint8Array");
          return false;
        }
        size_t length;
        bool shared;
        uint8_t* data;
        js::GetUint8ArrayLengthAndData(array, &length, &shared, &data);
        entry.bytes.assign(data, data + length);
      }
      std::lock_guard<std::mutex> lock(sBlobURLMutex);
      ReleaseRevokedBlobURLs(number(6));
      sBlobURLs[url] = std::move(entry);
      args.rval().setUndefined();
      return true;
    }
    case 1: {
      std::string origin;
      if (!ArgUTF8(cx, args.get(2), origin)) return false;
      std::lock_guard<std::mutex> lock(sBlobURLMutex);
      double now = number(3);
      ReleaseRevokedBlobURLs(now);
      auto it = sBlobURLs.find(BlobURLKey(url));
      bool removed = it != sBlobURLs.end() && it->second.revokedAt < 0 && it->second.origin == origin;
      if (removed) it->second.revokedAt = now;
      args.rval().setBoolean(removed);
      return true;
    }
    case 2: {
      std::string origin;
      if (!ArgUTF8(cx, args.get(2), origin)) return false;
      bool alsoIfRevoked = JS::ToBoolean(args.get(3));
      double now = number(4);
      std::vector<uint8_t> bytes;
      std::string type, name;
      bool isFile;
      double lastModified;
      {
        std::lock_guard<std::mutex> lock(sBlobURLMutex);
        auto it = sBlobURLs.find(BlobURLKey(url));
        // the triggering principal must subsume the entry's: here, the same origin
        if (it == sBlobURLs.end() || it->second.origin != origin ||
            (it->second.revokedAt >= 0 && (!alsoIfRevoked || now - it->second.revokedAt >= kBlobURLReleasingMs))) {
          args.rval().setNull();
          return true;
        }
        bytes = it->second.bytes;
        type = it->second.type;
        isFile = it->second.isFile;
        name = it->second.name;
        lastModified = it->second.lastModified;
      }
      JS::RootedObject array(cx, JS::Uint8Array::create(cx, bytes.size()).asObject());
      if (!array) return false;
      {
        JS::AutoCheckCannotGC nogc;
        bool shared;
        uint8_t* data = JS_GetUint8ArrayData(array, &shared, nogc);
        if (!bytes.empty()) memcpy(data, bytes.data(), bytes.size());
      }
      JS::RootedValueArray<4> entry(cx);
      entry[0].setObject(*array);
      if (!NewString(cx, type.data(), type.size(), entry[1]) || !NewString(cx, name.data(), name.size(), entry[2])) return false;
      entry[3].setNumber(lastModified);
      JSObject* result = JS::NewArrayObject(cx, JS::HandleValueArray::subarray(entry, 0, isFile ? 4 : 2));
      if (!result) return false;
      args.rval().setObject(*result);
      return true;
    }
    case 3: {
      std::lock_guard<std::mutex> lock(sBlobURLMutex);
      auto it = sBlobURLs.find(BlobURLKey(url));
      args.rval().setBoolean(it != sBlobURLs.end() && it->second.revokedAt < 0);
      return true;
    }
    case 4: {
      std::lock_guard<std::mutex> lock(sBlobURLMutex);
      double now = number(2);
      ReleaseRevokedBlobURLs(now);
      for (auto& [key, entry] : sBlobURLs) {
        if (entry.owner == url && entry.revokedAt < 0) entry.revokedAt = now;
      }
      args.rval().setUndefined();
      return true;
    }
    case 5: {
      std::lock_guard<std::mutex> lock(sBlobURLMutex);
      double total = 0;
      for (auto& [key, entry] : sBlobURLs) total += entry.bytes.capacity() + key.capacity() + sizeof(entry);
      args.rval().setDouble(total);
      return true;
    }
  }
  JS_ReportErrorASCII(cx, "__mrtBlobURL: unknown op");
  return false;
}

// __mrtIntegrity(integrity, bytes): whether `bytes`, a Uint8Array, has the hash that `integrity` asks
// for (src/integrity.rs): bridge.js's fetch of a blob: URL.
NATIVE(Global_mrtIntegrity) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  std::string integrity;
  if (!ArgUTF8(cx, args.get(0), integrity)) return false;
  JS::AutoCheckCannotGC nogc;
  JSObject* array = JS::Uint8Array::unwrap(args.get(1).isObject() ? &args.get(1).toObject() : nullptr).asObject();
  if (!array) {
    JS_ReportErrorASCII(cx, "__mrtIntegrity: bytes must be a Uint8Array");
    return false;
  }
  size_t length;
  bool shared;
  uint8_t* data;
  js::GetUint8ArrayLengthAndData(array, &length, &shared, &data);
  args.rval().setBoolean(mrt_integrity_matches(integrity.data(), integrity.size(), data, length));
  return true;
}

// ---- CompressionStream and DecompressionStream (dom/compression) ----
//
// Gecko's format algorithms (FormatZlib.cpp, FormatBrotli.cpp): the same libraries, parameters and
// 16 KB output buffers, each buffer moved into its chunk's ArrayBuffer as nsJSUtils::
// MoveBufferAsUint8Array does (so a 2-byte chunk holds 16 KB, as in Firefox). The transform stream
// around them is prelude.js's. zstd is not built: release Firefox refuses it
// (dom.compression_streams.zstd.enabled is false), and prelude.js throws Gecko's TypeError for it.
enum class CompressionFormat { Deflate, Deflate_raw, Gzip, Brotli };

// One stream's state: TransformerAlgorithmsBase's subclasses, by format and direction.
struct CompressionAlgorithms {
  CompressionFormat mFormat;
  bool mDecompress;
  // DecompressionStreamAlgorithms::mObservedStreamEnd
  bool mObservedStreamEnd = false;
  z_stream mZStream{};
  BrotliEncoderState* mEncoder = nullptr;
  BrotliDecoderState* mDecoder = nullptr;
  ~CompressionAlgorithms() {
    if (mFormat != CompressionFormat::Brotli) {
      if (mDecompress) inflateEnd(&mZStream);
      else deflateEnd(&mZStream);
    }
    if (mEncoder) BrotliEncoderDestroyInstance(mEncoder);
    if (mDecoder) BrotliDecoderDestroyInstance(mDecoder);
  }
};

// The handle's reflector owns the algorithms (Gecko: the TransformStream's algorithms, freed with it).
static void CompressionAlgorithms_finalize(JS::GCContext* gcx, JSObject* obj) {
  delete JS::GetMaybePtrFromReservedSlot<CompressionAlgorithms>(obj, 0);
}
static const JSClassOps kCompressionAlgorithmsOps = {nullptr, nullptr, nullptr, nullptr, nullptr,
                                                     nullptr, CompressionAlgorithms_finalize, nullptr, nullptr, nullptr};
static const JSClass kCompressionAlgorithmsClass = {"CompressionAlgorithms",
                                                    JSCLASS_HAS_RESERVED_SLOTS(1) | JSCLASS_FOREGROUND_FINALIZE,
                                                    &kCompressionAlgorithmsOps};

// FormatZlib.cpp's ZLibWindowBits
static int ZLibWindowBits(CompressionFormat format) {
  switch (format) {
    case CompressionFormat::Deflate: return 15;
    case CompressionFormat::Deflate_raw: return -15;
    case CompressionFormat::Gzip: return 31;
    default: return 0;
  }
}

static const size_t kCompressionBufferSize = 16384;

// nsJSUtils::MoveBufferAsUint8Array, appended to `out`
static bool AppendCompressionChunk(JSContext* cx, JS::UniqueChars& buffer, size_t written, JS::MutableHandleVector<JSObject*> out) {
  mozilla::UniquePtr<void, JS::FreePolicy> contents(buffer.release());
  JS::RootedObject arrayBuffer(cx, JS::NewArrayBufferWithContents(cx, written, std::move(contents)));
  if (!arrayBuffer) return false;
  JS::RootedObject view(cx, JS_NewUint8ArrayWithBuffer(cx, arrayBuffer, 0, int64_t(written)));
  return view && out.append(view);
}

// The algorithms' TypeErrors (ErrorResult::ThrowTypeError): the message, which prelude.js throws as
// a TypeError
static thread_local std::string sCompressionError;
static bool ThrowCompressionError(JSContext* cx, const std::string& message) {
  sCompressionError = message;
  return false;
}

// ZLibCompressionStreamAlgorithms::Compress and BrotliCompressionStreamAlgorithms::Compress
static bool CompressionCompress(JSContext* cx, CompressionAlgorithms* alg, const std::vector<uint8_t>& input, bool flush,
                                JS::MutableHandleVector<JSObject*> out) {
  if (alg->mFormat == CompressionFormat::Brotli) {
    size_t inputLength = input.size();
    const uint8_t* inputBuffer = input.data();
    do {
      JS::UniqueChars buffer(static_cast<char*>(JS_malloc(cx, kCompressionBufferSize)));
      if (!buffer) return ThrowCompressionError(cx, "Out of memory");
      size_t outputLength = kCompressionBufferSize;
      uint8_t* outputBuffer = reinterpret_cast<uint8_t*>(buffer.get());
      if (!BrotliEncoderCompressStream(alg->mEncoder, flush ? BROTLI_OPERATION_FINISH : BROTLI_OPERATION_PROCESS,
                                       &inputLength, &inputBuffer, &outputLength, &outputBuffer, nullptr)) {
        return ThrowCompressionError(cx, "Unexpected compression error");
      }
      size_t written = kCompressionBufferSize - outputLength;
      if (written > 0 && !AppendCompressionChunk(cx, buffer, written, out)) return false;
    } while (BrotliEncoderHasMoreOutput(alg->mEncoder));
    return true;
  }
  z_stream& zs = alg->mZStream;
  zs.avail_in = input.size();
  zs.next_in = const_cast<uint8_t*>(input.data());
  do {
    JS::UniqueChars buffer(static_cast<char*>(JS_malloc(cx, kCompressionBufferSize)));
    if (!buffer) return ThrowCompressionError(cx, "Out of memory");
    zs.avail_out = kCompressionBufferSize;
    zs.next_out = reinterpret_cast<uint8_t*>(buffer.get());
    int err = deflate(&zs, flush ? Z_FINISH : Z_NO_FLUSH);
    if (err != Z_OK && err != Z_STREAM_END && err != Z_BUF_ERROR) return ThrowCompressionError(cx, "Unexpected compression error");
    size_t written = kCompressionBufferSize - zs.avail_out;
    if (!written) break;
    if (!AppendCompressionChunk(cx, buffer, written, out)) return false;
  } while (zs.avail_out == 0);
  return true;
}

// ZLibDecompressionStreamAlgorithms::Decompress and BrotliDecompressionStreamAlgorithms::Decompress:
// whether the input was fully consumed
static bool CompressionDecompress(JSContext* cx, CompressionAlgorithms* alg, const std::vector<uint8_t>& input, bool flush,
                                  JS::MutableHandleVector<JSObject*> out, bool* fullyConsumed) {
  if (alg->mFormat == CompressionFormat::Brotli) {
    size_t inputLength = input.size();
    const uint8_t* inputBuffer = input.data();
    do {
      JS::UniqueChars buffer(static_cast<char*>(JS_malloc(cx, kCompressionBufferSize)));
      if (!buffer) return ThrowCompressionError(cx, "Out of memory");
      size_t outputLength = kCompressionBufferSize;
      uint8_t* outputBuffer = reinterpret_cast<uint8_t*>(buffer.get());
      BrotliDecoderResult rv = BrotliDecoderDecompressStream(alg->mDecoder, &inputLength, &inputBuffer, &outputLength, &outputBuffer, nullptr);
      switch (rv) {
        case BROTLI_DECODER_RESULT_ERROR:
          return ThrowCompressionError(cx, std::string("Brotli decompression error: ") +
                                               BrotliDecoderErrorString(BrotliDecoderGetErrorCode(alg->mDecoder)));
        case BROTLI_DECODER_RESULT_SUCCESS:
          alg->mObservedStreamEnd = true;
          break;
        case BROTLI_DECODER_RESULT_NEEDS_MORE_INPUT:
        case BROTLI_DECODER_RESULT_NEEDS_MORE_OUTPUT:
          break;
        default:
          return ThrowCompressionError(cx, "Unexpected decompression error");
      }
      size_t written = kCompressionBufferSize - outputLength;
      if (written > 0 && !AppendCompressionChunk(cx, buffer, written, out)) return false;
    } while (BrotliDecoderHasMoreOutput(alg->mDecoder));
    *fullyConsumed = inputLength == 0;
    return true;
  }
  z_stream& zs = alg->mZStream;
  zs.avail_in = input.size();
  zs.next_in = const_cast<uint8_t*>(input.data());
  do {
    JS::UniqueChars buffer(static_cast<char*>(JS_malloc(cx, kCompressionBufferSize)));
    if (!buffer) return ThrowCompressionError(cx, "Out of memory");
    zs.avail_out = kCompressionBufferSize;
    zs.next_out = reinterpret_cast<uint8_t*>(buffer.get());
    int err = inflate(&zs, flush ? Z_FINISH : Z_NO_FLUSH);
    switch (err) {
      case Z_DATA_ERROR:
        return ThrowCompressionError(cx, std::string("The input data is corrupted: ") + (zs.msg ? zs.msg : ""));
      case Z_MEM_ERROR:
        return ThrowCompressionError(cx, "Out of memory");
      case Z_NEED_DICT:
        return ThrowCompressionError(cx, "The stream needs a preset dictionary but such setup is unsupported");
      case Z_STREAM_END:
        alg->mObservedStreamEnd = true;
        break;
      case Z_OK:
      case Z_BUF_ERROR:
        break;
      default:
        return ThrowCompressionError(cx, "Unexpected decompression error");
    }
    size_t written = kCompressionBufferSize - zs.avail_out;
    if (!written) break;
    if (!AppendCompressionChunk(cx, buffer, written, out)) return false;
  } while (zs.avail_out == 0 && !alg->mObservedStreamEnd);
  *fullyConsumed = zs.avail_in == 0;
  return true;
}

// __mrtCompression(op, ...): prelude.js's CompressionStream and DecompressionStream:
//   0 (format, decompress): a handle to new algorithms (ZLib...Algorithms::Init, Brotli...::Init);
//     `format` 0 deflate, 1 deflate-raw, 2 gzip, 3 brotli
//   1 (handle, bytes, flush): the transform (bytes a Uint8Array) or, with `flush`, the flush (bytes
//     undefined): [chunks, fullyConsumed, observedStreamEnd], or the message of the algorithm's
//     TypeError
NATIVE(Global_mrtCompression) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  int32_t op = args.get(0).isInt32() ? args.get(0).toInt32() : -1;
  if (op == 0) {
    int32_t format = args.get(1).isInt32() ? args.get(1).toInt32() : -1;
    if (format < 0 || format > 3) {
      JS_ReportErrorASCII(cx, "__mrtCompression: unknown format");
      return false;
    }
    auto alg = std::make_unique<CompressionAlgorithms>();
    alg->mFormat = CompressionFormat(format);
    alg->mDecompress = JS::ToBoolean(args.get(2));
    bool ok;
    if (alg->mFormat == CompressionFormat::Brotli) {
      if (alg->mDecompress) ok = (alg->mDecoder = BrotliDecoderCreateInstance(nullptr, nullptr, nullptr)) != nullptr;
      else ok = (alg->mEncoder = BrotliEncoderCreateInstance(nullptr, nullptr, nullptr)) != nullptr;
    } else if (alg->mDecompress) {
      ok = inflateInit2(&alg->mZStream, ZLibWindowBits(alg->mFormat)) == Z_OK;
    } else {
      ok = deflateInit2(&alg->mZStream, Z_DEFAULT_COMPRESSION, Z_DEFLATED, ZLibWindowBits(alg->mFormat), 8, Z_DEFAULT_STRATEGY) == Z_OK;
    }
    if (!ok) {
      // the constructor's "Not enough memory" (an UnknownError DOMException in Gecko)
      JS_ReportOutOfMemory(cx);
      return false;
    }
    JSObject* handle = JS_NewObject(cx, &kCompressionAlgorithmsClass);
    if (!handle) return false;
    JS::SetReservedSlot(handle, 0, JS::PrivateValue(alg.release()));
    args.rval().setObject(*handle);
    return true;
  }
  if (op == 1) {
    JSObject* handle = args.get(1).isObject() ? &args.get(1).toObject() : nullptr;
    if (!handle || JS::GetClass(handle) != &kCompressionAlgorithmsClass) {
      JS_ReportErrorASCII(cx, "__mrtCompression: not a handle");
      return false;
    }
    auto* alg = JS::GetMaybePtrFromReservedSlot<CompressionAlgorithms>(handle, 0);
    bool flush = JS::ToBoolean(args.get(3));
    // the input copied out first: the loop allocates, and a GC may move a small array's inline data
    std::vector<uint8_t> input;
    if (!flush) {
      JS::AutoCheckCannotGC nogc;
      JSObject* array = JS::Uint8Array::unwrap(args.get(2).isObject() ? &args.get(2).toObject() : nullptr).asObject();
      if (!array) {
        JS_ReportErrorASCII(cx, "__mrtCompression: bytes must be a Uint8Array");
        return false;
      }
      size_t length;
      bool shared;
      uint8_t* data;
      js::GetUint8ArrayLengthAndData(array, &length, &shared, &data);
      input.assign(data, data + length);
    }
    JS::RootedVector<JSObject*> chunks(cx);
    bool fullyConsumed = true;
    sCompressionError.clear();
    if (alg->mDecompress ? !CompressionDecompress(cx, alg, input, flush, &chunks, &fullyConsumed)
                         : !CompressionCompress(cx, alg, input, flush, &chunks)) {
      if (sCompressionError.empty()) return false;
      // the algorithm failed: its message, and no chunks (Gecko enqueues none when aRv failed)
      return NewString(cx, sCompressionError.data(), sCompressionError.size(), args.rval());
    }
    JS::RootedValueVector values(cx);
    for (JSObject* chunk : chunks) {
      if (!values.append(JS::ObjectValue(*chunk))) return false;
    }
    JS::RootedValueArray<3> result(cx);
    JSObject* list = JS::NewArrayObject(cx, values);
    if (!list) return false;
    result[0].setObject(*list);
    result[1].setBoolean(fullyConsumed);
    result[2].setBoolean(alg->mObservedStreamEnd);
    JSObject* triple = JS::NewArrayObject(cx, result);
    if (!triple) return false;
    args.rval().setObject(*triple);
    return true;
  }
  JS_ReportErrorASCII(cx, "__mrtCompression: unknown op");
  return false;
}

// __mrtWorker(op, ...): the page's side of its workers (worker.rs), for bridge.js's Worker:
//   0 (config, origin, secure, isolated, at, shared): start a worker; its id. `config` is a JSON string
//     the worker's own __mrt.workerStart reads (its URL, name, type, the owner's bridge context);
//     `shared` makes its global a SharedWorkerGlobalScope.
//   1 (id, data, at): a message for it (data encoded by clone_codec.js), a task at `at`
//   2 (now): [id, at] of the worker task due first, on the parent clock, or null
//   3 (id): run that worker's next task; what it handed its parent, a JSON array text
//   4 (id): terminate it
NATIVE(Global_mrtWorker) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  int32_t op = args.get(0).isInt32() ? args.get(0).toInt32() : -1;
  void* host = tJs->host;
  OutsideScript waiting;  // (the page's thread waits while the worker's runs)
  switch (op) {
    case 0: {
      std::string config, origin;
      if (!ArgUTF8(cx, args.get(1), config) || !ArgUTF8(cx, args.get(2), origin)) return false;
      double at = args.get(5).isNumber() ? args.get(5).toNumber() : 0;
      args.rval().setInt32(mrt_worker_new(host, config.data(), config.size(), origin.data(), origin.size(),
                                          JS::ToBoolean(args.get(3)), JS::ToBoolean(args.get(4)), at,
                                          JS::ToBoolean(args.get(6))));
      return true;
    }
    case 1: {
      std::string data;
      if (!ArgUTF8(cx, args.get(2), data)) return false;
      mrt_worker_post(host, args.get(1).toNumber(), data.data(), data.size(), args.get(3).toNumber());
      args.rval().setUndefined();
      return true;
    }
    case 2: {
      double at = 0;
      int32_t id = mrt_worker_next(host, args.get(1).isNumber() ? args.get(1).toNumber() : 0, &at);
      if (id < 0) {
        args.rval().setNull();
        return true;
      }
      JS::RootedValueArray<2> pair(cx);
      pair[0].setInt32(id);
      pair[1].setDouble(at);
      JSObject* array = JS::NewArrayObject(cx, pair);
      if (!array) return false;
      args.rval().setObject(*array);
      return true;
    }
    case 3: {
      const char* out = nullptr;
      size_t len = 0;
      mrt_worker_run(host, args.get(1).toNumber(), &out, &len);
      return NewString(cx, out, len, args.rval());
    }
    case 4:
      mrt_worker_terminate(host, args.get(1).toNumber());
      args.rval().setUndefined();
      return true;
  }
  JS_ReportErrorASCII(cx, "__mrtWorker: unknown op");
  return false;
}

// __mrtWorkerOut(json): what a worker hands its parent at the end of the task (a message, an error
// report, its close), kept by worker.rs until the task ends.
NATIVE(Global_mrtWorkerOut) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  std::string s;
  if (!ArgUTF8(cx, args.get(0), s)) return false;
  mrt_worker_out(tJs->host, s.data(), s.size());
  args.rval().setUndefined();
  return true;
}

// __mrtWorkerScope.runScript(source, url, muted, baseURL): a classic worker script, or one importScripts loaded,
// in the worker's global (WorkerScriptLoader's EvaluateScript). 0 once it ran; the SyntaxError, returned
// and not thrown, when it does not compile (Gecko fails the load then: a plain error event at the
// Worker, or the error importScripts throws); what it throws while running, thrown. `muted`: compiled
// with muted errors, as an imported script of another origin is (mMutedErrorFlag). `baseURL`: what its
// import() calls resolve against, about:blank for a muted one (its ScriptFetchInfo; a worker's scripts
// have no CORS mode).
NATIVE(WorkerScope_runScript) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  std::string src, url, baseURL;
  if (!ArgUTF8(cx, args.get(0), src) || !ArgUTF8(cx, args.get(1), url) || !ArgUTF8(cx, args.get(3), baseURL)) return false;
  JS::CompileOptions options(cx);
  options.setFileAndLine(url.c_str(), 1);
  options.setMutedErrors(JS::ToBoolean(args.get(2)));
  JS::SourceText<mozilla::Utf8Unit> text;
  if (!text.init(cx, src.data(), src.size(), JS::SourceOwnership::Borrowed)) return false;
  JS::RootedScript script(cx, JS::Compile(cx, options, text));
  if (!script) {
    JS::RootedValue error(cx);
    if (!JS_GetPendingException(cx, &error)) return false;
    JS_ClearPendingException(cx);
    args.rval().set(error);
    return true;
  }
  JS::SetScriptPrivate(script, JS::PrivateValue(new ScriptFetchInfo(std::move(baseURL), false)));
  JS::RootedValue rval(cx);
  if (!JS_ExecuteScript(cx, script, &rval)) return false;
  args.rval().setInt32(0);
  return true;
}

// ---- (task 6284c) the checkpoint loader's value builder ----
//
// A binary image's graph reaches restore.js without JSON: the Rust loader walks the validated graph
// and makes each value here, leaves first, on a rooted stack; an array or an object takes its parts
// from the top. The values are those JSON.parse would make of the loader's JSON (an object's keys
// defined in the order given, as JSON.parse defines them).

// The builder's stack, made on first use.
static JS::GCVector<JS::Value, 0, js::SystemAllocPolicy>* GraphStack(MrtJs* js) {
  if (!js->graphStack) {
    js->graphStack = std::make_unique<JS::PersistentRooted<JS::GCVector<JS::Value, 0, js::SystemAllocPolicy>>>(js->cx);
  }
  return &js->graphStack->get();
}

// Note a failed operation (its pending exception cleared).
static void GraphFail(MrtJs* js) {
  JS_ClearPendingException(js->cx);
  js->graphFailed = true;
}

// A value of `kind` (MRT_GRAPH_*): `number` for a number, `len` bytes of UTF-8 at `text` for a
// string or an atom (a property name), `len` UTF-16 code units at `text` for MRT_GRAPH_UTF16.
static bool GraphValue(JSContext* cx, int kind, double number, const char* text, size_t len, JS::MutableHandleValue out) {
  switch (kind) {
  case MRT_GRAPH_UNDEFINED: out.setUndefined(); return true;
  case MRT_GRAPH_NULL: out.setNull(); return true;
  case MRT_GRAPH_FALSE: out.setBoolean(false); return true;
  case MRT_GRAPH_TRUE: out.setBoolean(true); return true;
  case MRT_GRAPH_NUMBER: out.setNumber(number); return true;
  case MRT_GRAPH_STRING:
  case MRT_GRAPH_ATOM: {
    bool ascii = true;
    for (size_t i = 0; i < len && ascii; i++) ascii = static_cast<unsigned char>(text[i]) < 0x80;
    JSString* str = kind == MRT_GRAPH_ATOM && ascii ? JS_AtomizeStringN(cx, text, len)
                    : ascii ? JS_NewStringCopyN(cx, text, len)
                            : JS_NewStringCopyUTF8N(cx, JS::UTF8Chars(text, len));
    if (!str) return false;
    out.setString(str);
    return true;
  }
  case MRT_GRAPH_UTF16: {
    JSString* str = JS_NewUCStringCopyN(cx, reinterpret_cast<const char16_t*>(text), len);
    if (!str) return false;
    out.setString(str);
    return true;
  }
  }
  return false;
}

int mrt_js_graph_begin(MrtJs* js) {
  GraphStack(js)->clear();
  js->graphFailed = false;
  return 1;
}

void mrt_js_graph_push(MrtJs* js, int kind, double number, const char* text, size_t len) {
  if (js->graphFailed) return;
  JSContext* cx = js->cx;
  JSAutoRealm realm(cx, *js->global);
  JS::RootedValue v(cx);
  if (!GraphValue(cx, kind, number, text, len, &v) || !GraphStack(js)->append(v)) GraphFail(js);
}

void mrt_js_graph_array(MrtJs* js, size_t n) {
  if (js->graphFailed) return;
  JSContext* cx = js->cx;
  JSAutoRealm realm(cx, *js->global);
  auto* stack = GraphStack(js);
  if (n > stack->length()) return GraphFail(js);
  size_t start = stack->length() - n;
  JSObject* array = JS::NewArrayObject(cx, JS::HandleValueArray::fromMarkedLocation(n, stack->begin() + start));
  if (!array) return GraphFail(js);
  stack->shrinkTo(start);
  if (!stack->append(JS::ObjectValue(*array))) GraphFail(js);
}

void mrt_js_graph_object(MrtJs* js, size_t n) {
  if (js->graphFailed) return;
  JSContext* cx = js->cx;
  JSAutoRealm realm(cx, *js->global);
  auto* stack = GraphStack(js);
  if (n > stack->length() / 2) return GraphFail(js);
  size_t start = stack->length() - 2 * n;
  JS::RootedObject object(cx, JS_NewPlainObject(cx));
  if (!object) return GraphFail(js);
  JS::RootedString key(cx);
  JS::RootedId id(cx);
  JS::RootedValue v(cx);
  for (size_t i = 0; i < n; i++) {
    const JS::Value& k = (*stack)[start + 2 * i];
    if (!k.isString()) return GraphFail(js);
    key = k.toString();
    v = (*stack)[start + 2 * i + 1];
    if (!JS_StringToId(cx, key, &id) || !JS_DefinePropertyById(cx, object, id, v, JSPROP_ENUMERATE)) return GraphFail(js);
  }
  stack->shrinkTo(start);
  if (!stack->append(JS::ObjectValue(*object))) GraphFail(js);
}

int mrt_js_graph_finish(MrtJs* js) {
  JSContext* cx = js->cx;
  JSAutoRealm realm(cx, *js->global);
  auto* stack = GraphStack(js);
  bool ok = !js->graphFailed && stack->length() == 1 && stack->back().isObject();
  JS::RootedValue graph(cx, ok ? stack->back() : JS::UndefinedValue());
  stack->clear();
  if (!ok || !JS_DefineProperty(cx, *js->global, "$mrtGraph", graph, JSPROP_ENUMERATE)) {
    JS_ClearPendingException(cx);
    return 0;
  }
  return 1;
}

void mrt_js_graph_end(MrtJs* js) {
  js->graphStack.reset();
  js->fillNames.reset();
  js->fillIds.reset();
  js->graphFailed = false;
}

#include "native_checkpoint.h"

// __mrtDebuggerEval(source[, nursery]): a debugging aid (the string census, GAPS B89), as Gecko's worker
// debugger global is one: `source` runs in a new global of its own compartment and zone, with
// `Debugger` defined and this global as `target`; its result as a string, or the exception's text.
static const JSClass kDebuggerGlobalClass = {"MrtDebuggerGlobal", JSCLASS_GLOBAL_FLAGS, &JS::DefaultGlobalClassOps};

// weakKeys(collection) in the debugger global: the keys of a WeakMap or WeakSet of another
// compartment, wrapped into this one, in no defined order; null for any other object. The checkpoint
// writer (src/checkpoint/capture.js) reads a page's weak collections with it; no page code runs.
NATIVE(DebuggerGlobal_weakKeys) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!args.get(0).isObject()) {
    JS_ReportErrorASCII(cx, "weakKeys: not an object");
    return false;
  }
  JS::RootedObject collection(cx, &args[0].toObject());
  JS::RootedObject keys(cx);
  if (!JS_NondeterministicGetWeakMapKeys(cx, collection, &keys)) return false;
  if (!keys && !JS_NondeterministicGetWeakSetKeys(cx, collection, &keys)) return false;
  args.rval().setObjectOrNull(keys);
  return true;
}

// checkpointGraphOut(bytes, length) in the debugger global (task c9ec5): hands the first `length`
// bytes of Uint8Array `bytes`, the binary graph section capture.js encoded, to the page's host
// (mrt_checkpoint_graph_out), so the save takes the graph without any JSON text.
NATIVE(DebuggerGlobal_checkpointGraphOut) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  JSObject* array = args.get(0).isObject() ? js::CheckedUnwrapStatic(&args[0].toObject()) : nullptr;
  if (!array || !JS_IsUint8Array(array) || !args.get(1).isNumber()) {
    JS_ReportErrorASCII(cx, "checkpointGraphOut: not a Uint8Array and a length");
    return false;
  }
  double wanted = args[1].toNumber();
  if (!(wanted >= 0 && wanted <= double(JS_GetTypedArrayLength(array)))) {
    JS_ReportErrorASCII(cx, "checkpointGraphOut: length past the array");
    return false;
  }
  JS::AutoCheckCannotGC nogc;
  bool shared;
  size_t length;
  uint8_t* data;
  js::GetUint8ArrayLengthAndData(array, &length, &shared, &data);
  mrt_checkpoint_graph_out(tJs->host, data, size_t(wanted));
  return true;
}

#ifdef MRT_HEAP_IMAGE
// checkpointHeapImage(objects) in the debugger global (task ecc1f, the heap image experiment; only
// with an engine that has js/experimental/HeapImage.h): the engine images the page objects it admits
// as raw cells (JS::HeapImage::Write, in the page's realm) and the image goes to the page's host
// (mrt_checkpoint_heap_out). Returns, per object, its cell index or -1.
NATIVE(DebuggerGlobal_checkpointHeapImage) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject list(cx, args.get(0).isObject() ? &args[0].toObject() : nullptr);
  bool isArray = false;
  uint32_t length = 0;
  if (!list || !JS::IsArrayObject(cx, list, &isArray) || !isArray || !JS::GetArrayLength(cx, list, &length)) {
    JS_ReportErrorASCII(cx, "checkpointHeapImage: not an array");
    return false;
  }
  JS::RootedVector<JSObject*> candidates(cx);
  JS::RootedValue v(cx);
  for (uint32_t i = 0; i < length; i++) {
    if (!JS_GetElement(cx, list, i, &v)) return false;
    // (the page's object behind the debugger realm's wrapper)
    if (!candidates.append(v.isObject() ? js::UncheckedUnwrap(&v.toObject()) : nullptr)) return false;
  }
  JS::HeapImage::Bytes bytes;
  JS::HeapImage::Indices cellOf;
  JS::HeapImage::WriteStats stats;
  {
    JSAutoRealm realm(cx, *tJs->global);
    if (!JS::HeapImage::Write(cx, candidates, bytes, cellOf, &stats)) return false;
  }
  mrt_checkpoint_heap_out(tJs->host, bytes.begin(), bytes.length());
  JS::RootedValueVector cells(cx);
  for (uint32_t cell : cellOf) {
    if (!cells.append(JS::Int32Value(cell == JS::HeapImage::NotAdmitted ? -1 : int32_t(cell)))) return false;
  }
  JSObject* result = JS::NewArrayObject(cx, cells);
  if (!result) return false;
  args.rval().setObject(*result);
  return true;
}
#endif

// promiseHandled(promise) in the debugger global (task a6bb2): whether a settled page promise has a
// handler, or was marked handled (JS::GetPromiseIsHandled). The writer saves it so the loader can
// leave a handled rejection out of the runtime's rejection tracking.
NATIVE(DebuggerGlobal_promiseHandled) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* object = args.get(0).isObject() ? js::CheckedUnwrapStatic(&args[0].toObject()) : nullptr;
  JS::RootedObject promise(cx, object);
  if (!promise || !JS::IsPromiseObject(promise)) {
    JS_ReportErrorASCII(cx, "promiseHandled: not a promise");
    return false;
  }
  args.rval().setBoolean(JS::GetPromiseIsHandled(promise));
  return true;
}

// homeObject(method) in the debugger global (task a6bb2): the home object a method written with
// method syntax keeps for `super` (FunctionExtended::METHOD_HOMEOBJECT_SLOT, extended slot 0), or
// undefined. The Debugger does not expose it. js::GetFunctionNativeReserved reads an extended slot
// of any function in a release engine (its assertion that the function is native is debug-only);
// the writer calls this only for a scripted, non-arrow function whose source is method syntax.
NATIVE(DebuggerGlobal_homeObject) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  JSObject* object = args.get(0).isObject() ? js::CheckedUnwrapStatic(&args[0].toObject()) : nullptr;
  if (!object || !JS_ObjectIsFunction(object)) {
    JS_ReportErrorASCII(cx, "homeObject: not a function");
    return false;
  }
#ifdef JS_DEBUG
  return true;
#else
  if (!js::FunctionHasNativeReserved(object)) return true;
  JS::RootedValue home(cx, js::GetFunctionNativeReserved(object, 0));
  if (!home.isObject()) return true;
  if (!JS_WrapValue(cx, &home)) return false;
  args.rval().set(home);
  return true;
#endif
}

// scriptFetchInfo(fn) in the debugger global (task 5d91cf8c): [baseURL, withCredentials], what the
// import() calls of a scripted function use (its script's ScriptFetchInfo), or null when it has none.
NATIVE(DebuggerGlobal_scriptFetchInfo) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setNull();
  JS::RootedObject object(cx, args.get(0).isObject() ? js::CheckedUnwrapStatic(&args[0].toObject()) : nullptr);
  if (!object || !JS_ObjectIsFunction(object)) {
    JS_ReportErrorASCII(cx, "scriptFetchInfo: not a function");
    return false;
  }
  RefPtr<ScriptFetchInfo> info;
  {
    JSAutoRealm ar(cx, object);
    JS::RootedFunction fun(cx, JS_GetObjectFunction(object));
    JSScript* script = JS_GetFunctionScript(cx, fun);
    if (!script && JS_IsExceptionPending(cx)) return false;
    info = GetScriptFetchInfoOrNull(cx, script);
  }
  if (!info) return true;
  JS::RootedValueArray<2> parts(cx);
  if (!NewString(cx, info->mBaseURL.data(), info->mBaseURL.size(), parts[0])) return false;
  parts[1].setBoolean(info->mWithCredentials);
  JSObject* made = JS::NewArrayObject(cx, parts);
  if (!made) return false;
  args.rval().setObject(*made);
  return true;
}

// A hidden binding of a finished scope (task ad7a0), for lexicalThis and fieldKeys: `name` of the
// scope behind Debugger.Environment `wrapper`, whose own name lookup refuses such names (they are no
// identifiers). Its reserved slot 0 holds its referent (DebuggerEnvironment::ENV_SLOT) as a private
// pointer: a DebugEnvironmentProxy, whose target is the engine's environment object, where the
// binding is a plain property when a closure uses it. `cls`, if given, is the class that object must
// have. Returns [value], "uninitialized" (a lexical binding not initialized yet), or undefined when
// the scope keeps no such binding (or its slot was optimized out). Both layouts are the pinned
// engine's; the built-ins fixture checks them.
static bool CheckpointHiddenBinding(JSContext* cx, JS::CallArgs& args, const char* name, const char* cls) {
  args.rval().setUndefined();
  JSObject* wrapper = args.get(0).isObject() ? &args[0].toObject() : nullptr;
  if (!wrapper || strcmp(JS::GetClass(wrapper)->name, "Environment") != 0 || JSCLASS_RESERVED_SLOTS(JS::GetClass(wrapper)) < 2) {
    JS_ReportErrorASCII(cx, "hidden binding: not a Debugger.Environment");
    return false;
  }
  JS::Value slot = JS::GetReservedSlot(wrapper, 0);
  if (slot.isUndefined()) return true;
  JSObject* referent = static_cast<JSObject*>(slot.toPrivate());
  if (js::IsProxy(referent)) referent = js::GetProxyTargetObject(referent);
  if (!referent || (cls && strcmp(JS::GetClass(referent)->name, cls) != 0)) return true;
  JS::RootedObject env(cx, referent);
  JS::RootedValue value(cx);
  {
    JSAutoRealm ar(cx, env);
    JS::RootedString atom(cx, JS_AtomizeAndPinString(cx, name));
    if (!atom) return false;
    JS::RootedId id(cx, JS::PropertyKey::fromPinnedString(atom));
    bool found = false;
    if (!JS_HasOwnPropertyById(cx, env, id, &found)) return false;
    if (!found) return true;
    if (!JS_GetPropertyById(cx, env, id, &value)) return false;
  }
  // (a slot no closure reads is optimized out: as if there were none)
  if (value.isMagic() && value.whyMagic() != JS_UNINITIALIZED_LEXICAL) return true;
  if (value.isMagic()) {
    JSString* text = JS_NewStringCopyZ(cx, "uninitialized");
    if (!text) return false;
    args.rval().setString(text);
    return true;
  }
  if (!JS_WrapValue(cx, &value)) return false;
  JS::RootedValueArray<1> items(cx);
  items[0].set(value);
  JSObject* array = JS::NewArrayObject(cx, items);
  if (!array) return false;
  args.rval().setObject(*array);
  return true;
}

// lexicalThis(environment) in the debugger global (task ad7a0): the `this` of a finished call (the
// `.this` binding of its CallObject, class "Call"), for the arrow functions it made that use `this`;
// "uninitialized" for a derived class's constructor left before super(); undefined when the scope
// keeps none (no arrow function or eval in it uses one) or is not a function call's.
NATIVE(DebuggerGlobal_lexicalThis) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  return CheckpointHiddenBinding(cx, args, ".this", "Call");
}

// fieldKeys(environment) in the debugger global (task ad7a0): the keys a class evaluated for its
// instance fields with computed keys, which its field initializers use at each construction: the
// `.fieldKeys` binding of the class's scope (the one with its name), [array]; undefined for a scope
// without one.
NATIVE(DebuggerGlobal_fieldKeys) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  return CheckpointHiddenBinding(cx, args, ".fieldKeys", nullptr);
}

// iteratorState(iterator) in the debugger global (task ad7a0): an Array Iterator's [target or null
// (done), next index, kind (0 keys, 1 values, 2 entries)] or a String Iterator's [string, next
// index]; undefined for any other object. Read from the iterator's reserved slots
// (ITERATOR_SLOT_TARGET 0, ITERATOR_SLOT_NEXT_INDEX 1, ARRAY_ITERATOR_SLOT_ITEM_KIND 2 in the
// engine's SelfHostingDefines.h), the pinned engine's layout, which the built-ins fixture checks.
NATIVE(DebuggerGlobal_iteratorState) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  JSObject* object = args.get(0).isObject() ? js::CheckedUnwrapStatic(&args[0].toObject()) : nullptr;
  if (!object) return true;
  const char* name = JS::GetClass(object)->name;
  const bool array = strcmp(name, "Array Iterator") == 0;
  // (an iterator prototype has the iterators' class name but no slots: undefined)
  if ((!array && strcmp(name, "String Iterator") != 0) || JSCLASS_RESERVED_SLOTS(JS::GetClass(object)) < (array ? 3u : 2u)) return true;
  JS::RootedValueArray<3> items(cx);
  items[0].set(JS::GetReservedSlot(object, 0));
  items[1].set(JS::GetReservedSlot(object, 1));
  items[2].set(array ? JS::GetReservedSlot(object, 2) : JS::UndefinedValue());
  if (!items[1].isNumber() || (array && !items[2].isInt32()) || (!array && !items[0].isString()) ||
      (array && !items[0].isObject() && !items[0].isNull())) {
    JS_ReportErrorASCII(cx, "iteratorState: unexpected slots");
    return false;
  }
  if (!JS_WrapValue(cx, items[0])) return false;
  JSObject* result = JS::NewArrayObject(cx, JS::HandleValueArray::subarray(items, 0, array ? 3 : 2));
  if (!result) return false;
  args.rval().setObject(*result);
  return true;
}

// resizableView(view) in the debugger global (task ad7a0): for a typed array or DataView over a
// resizable ArrayBuffer, [whether it tracks the buffer's length, its initial length, its initial byte
// offset], which decide its length and bounds as the buffer resizes; undefined for any other view.
// Read from the view's reserved slots (ArrayBufferViewObject::AUTO_LENGTH_SLOT 4, a boolean;
// INITIAL_LENGTH_SLOT 5 and INITIAL_BYTE_OFFSET_SLOT 6, size_t values as private values), the pinned
// engine's layout, which the built-ins fixture checks.
NATIVE(DebuggerGlobal_resizableView) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  JSObject* object = args.get(0).isObject() ? js::CheckedUnwrapStatic(&args[0].toObject()) : nullptr;
  if (!object || !JS_IsArrayBufferViewObject(object) || !JS::IsResizableArrayBufferView(object)) return true;
  // (the initial length and offset are size_t values kept as private values: their bits)
  JS::Value tracking = JS::GetReservedSlot(object, 4);
  JS::Value length = JS::GetReservedSlot(object, 5);
  JS::Value offset = JS::GetReservedSlot(object, 6);
  if (!tracking.isBoolean() || !length.isDouble() || !offset.isDouble()) {
    JS_ReportErrorASCII(cx, "resizableView: unexpected slots");
    return false;
  }
  JS::RootedValueArray<3> items(cx);
  items[0].set(tracking);
  items[1].setNumber(double(reinterpret_cast<uintptr_t>(length.toPrivate())));
  items[2].setNumber(double(reinterpret_cast<uintptr_t>(offset.toPrivate())));
  JSObject* result = JS::NewArrayObject(cx, items);
  if (!result) return false;
  args.rval().setObject(*result);
  return true;
}

// revokeTarget(function) in the debugger global (task ad7a0): for a Proxy's revoke function (a native
// function the engine made with Proxy.revocable), [its proxy] while the proxy is not revoked, [null]
// after; undefined for any other function that keeps no scripted proxy in its extended slot 0
// (ScriptedProxyHandler::REVOKE_SLOT). The slot is read as homeObject reads it, in a release engine
// only. A revoke function's slot is null once it ran: the writer then also checks its name and length.
NATIVE(DebuggerGlobal_revokeTarget) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  JSObject* object = args.get(0).isObject() ? js::CheckedUnwrapStatic(&args[0].toObject()) : nullptr;
  if (!object || !JS_ObjectIsFunction(object)) return true;
#ifdef JS_DEBUG
  return true;
#else
  if (!js::FunctionHasNativeReserved(object)) return true;
  JS::RootedValue proxy(cx, js::GetFunctionNativeReserved(object, 0));
  if (!proxy.isNull() && !(proxy.isObject() && js::IsScriptedProxy(&proxy.toObject()))) return true;
  if (!JS_WrapValue(cx, &proxy)) return false;
  JS::RootedValueArray<1> items(cx);
  items[0].set(proxy);
  JSObject* result = JS::NewArrayObject(cx, items);
  if (!result) return false;
  args.rval().setObject(*result);
  return true;
#endif
}

// promiseFlags(promise) in the debugger global (task 06b7b): [whether the promise has the engine's
// default resolving functions (made by `then`, an async function or JS::NewPromiseObject, never seen
// by script), whether those were used, whether it is an async function's]. Read from
// PromiseSlot_Flags (reserved slot 0; PROMISE_FLAG_DEFAULT_RESOLVING_FUNCTIONS 0x08,
// ..._ALREADY_RESOLVED 0x10, PROMISE_FLAG_ASYNC 0x20 in vm/PromiseObject.h),
// the pinned engine's layout, which the built-ins fixture checks.
NATIVE(DebuggerGlobal_promiseFlags) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject object(cx, args.get(0).isObject() ? js::CheckedUnwrapStatic(&args[0].toObject()) : nullptr);
  if (!object || !JS::IsPromiseObject(object)) {
    JS_ReportErrorASCII(cx, "promiseFlags: not a promise");
    return false;
  }
  JS::Value flags = JS::GetReservedSlot(object, 0);
  if (!flags.isInt32()) {
    JS_ReportErrorASCII(cx, "promiseFlags: unexpected slots");
    return false;
  }
  JS::RootedValueArray<3> items(cx);
  items[0].setBoolean(flags.toInt32() & 0x08);
  items[1].setBoolean(flags.toInt32() & 0x10);
  items[2].setBoolean(flags.toInt32() & 0x20);
  JSObject* result = JS::NewArrayObject(cx, items);
  if (!result) return false;
  args.rval().setObject(*result);
  return true;
}

// The JSNatives of a promise's resolve and reject functions (static in the engine's Promise.cpp),
// taken from a pair the first resolvingFunction call makes: a native function keeps its JSNative as
// a private value in its NativeFuncOrInterpretedEnvSlot (js/shadow/Function.h).
static JSNative sPromiseResolveNative = nullptr;
static JSNative sPromiseRejectNative = nullptr;

static JSNative CheckpointNativeOf(JSObject* function) {
  auto* shadow = reinterpret_cast<JS::shadow::Function*>(function);
  return reinterpret_cast<JSNative>(shadow->fixedSlots()[JS::shadow::Function::NativeFuncOrInterpretedEnvSlot].toPrivate());
}

NATIVE(CheckpointReferenceExecutor) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (args.get(0).isObject() && args.get(1).isObject()) {
    sPromiseResolveNative = CheckpointNativeOf(&args[0].toObject());
    sPromiseRejectNative = CheckpointNativeOf(&args[1].toObject());
  }
  args.rval().setUndefined();
  return true;
}

// resolvingFunction(function) in the debugger global (task 06b7b): for a promise's resolve or
// reject function (the pair `new Promise` passes its executor, or a thenable's `then` gets),
// ["resolve" or "reject", its promise], or [kind, null] once either of the pair ran (the engine
// clears both); undefined for any other function. The promise is its extended slot 0
// (ResolveFunctionSlot_Promise, RejectFunctionSlot_Promise in builtin/Promise.cpp), read as
// homeObject reads a slot, in a release engine only.
NATIVE(DebuggerGlobal_resolvingFunction) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  JSObject* object = args.get(0).isObject() ? js::CheckedUnwrapStatic(&args[0].toObject()) : nullptr;
  if (!object || !JS_ObjectIsFunction(object)) return true;
#ifdef JS_DEBUG
  return true;
#else
  if (!sPromiseResolveNative) {
    JSFunction* executor = JS_NewFunction(cx, CheckpointReferenceExecutor, 2, 0, "executor");
    if (!executor) return false;
    JS::RootedObject executorObject(cx, JS_GetFunctionObject(executor));
    if (!JS::NewPromiseObject(cx, executorObject)) return false;
    if (!sPromiseResolveNative || !sPromiseRejectNative || sPromiseResolveNative == sPromiseRejectNative) {
      JS_ReportErrorASCII(cx, "resolvingFunction: no reference pair");
      return false;
    }
  }
  const char* kind = JS_IsNativeFunction(object, sPromiseResolveNative) ? "resolve" :
                     JS_IsNativeFunction(object, sPromiseRejectNative) ? "reject" : nullptr;
  if (!kind || !js::FunctionHasNativeReserved(object)) return true;
  JS::RootedValue promise(cx, js::GetFunctionNativeReserved(object, 0));
  JS::RootedObject promiseObject(cx, promise.isObject() ? &promise.toObject() : nullptr);
  if (!promise.isUndefined() && !(promiseObject && JS::IsPromiseObject(promiseObject))) {
    JS_ReportErrorASCII(cx, "resolvingFunction: unexpected slots");
    return false;
  }
  if (promise.isUndefined()) promise.setNull();
  if (!JS_WrapValue(cx, &promise)) return false;
  JS::RootedValueArray<2> items(cx);
  JSString* text = JS_NewStringCopyZ(cx, kind);
  if (!text) return false;
  items[0].setString(text);
  items[1].set(promise);
  JSObject* result = JS::NewArrayObject(cx, items);
  if (!result) return false;
  args.rval().setObject(*result);
  return true;
#endif
}

// isDefined(object, name) in the debugger global: whether `object` (of another compartment) already
// has an own property `name`, without calling its resolve hook. The checkpoint's bootstrap table
// walks only the globals that exist, so it never makes a lazily created one.
NATIVE(DebuggerGlobal_isDefined) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* object = args.get(0).isObject() ? js::CheckedUnwrapStatic(&args[0].toObject()) : nullptr;
  if (!object || !args.get(1).isString()) {
    JS_ReportErrorASCII(cx, "isDefined: not an object and a name");
    return false;
  }
  JS::RootedObject target(cx, object);
  JS::RootedValue name(cx, args[1]);
  bool found = false;
  {
    JSAutoRealm ar(cx, target);
    JS::RootedId id(cx);
    if (!JS_WrapValue(cx, &name) || !JS_ValueToId(cx, name, &id) ||
        !JS_AlreadyHasOwnPropertyById(cx, target, id, &found)) {
      return false;
    }
  }
  args.rval().setBoolean(found);
  return true;
}

NATIVE(Global_mrtDebuggerEval) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  std::string src;
  if (!ArgUTF8(cx, args.get(0), src)) return false;
  JS::RootedObject target(cx, JS::CurrentGlobalOrNull(cx));
  JS::RealmOptions options;
  options.creationOptions().setNewCompartmentAndZone();
  JS::RootedObject dbgGlobal(cx, JS_NewGlobalObject(cx, &kDebuggerGlobalClass, nullptr, JS::DontFireOnNewGlobalHook, options));
  if (!dbgGlobal) return false;
  JS::RootedValue result(cx);
  {
    JSAutoRealm ar(cx, dbgGlobal);
    JS::RootedValue targetValue(cx, JS::ObjectValue(*target));
    // Reflect.parse, weakKeys, nativeState and makeInterface serve the checkpoint writer and loader
    // (src/checkpoint/).
    if (!JS::InitRealmStandardClasses(cx) || !JS_DefineDebuggerObject(cx, dbgGlobal) ||
        !JS_InitReflectParse(cx, dbgGlobal) ||
        !JS_DefineFunction(cx, dbgGlobal, "weakKeys", DebuggerGlobal_weakKeys, 1, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "isDefined", DebuggerGlobal_isDefined, 2, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "promiseHandled", DebuggerGlobal_promiseHandled, 1, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "checkpointGraphOut", DebuggerGlobal_checkpointGraphOut, 2, 0) ||
#ifdef MRT_HEAP_IMAGE
        !JS_DefineFunction(cx, dbgGlobal, "checkpointHeapImage", DebuggerGlobal_checkpointHeapImage, 1, 0) ||
#endif
        !JS_DefineFunction(cx, dbgGlobal, "homeObject", DebuggerGlobal_homeObject, 1, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "scriptFetchInfo", DebuggerGlobal_scriptFetchInfo, 1, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "lexicalThis", DebuggerGlobal_lexicalThis, 1, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "fieldKeys", DebuggerGlobal_fieldKeys, 1, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "iteratorState", DebuggerGlobal_iteratorState, 1, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "revokeTarget", DebuggerGlobal_revokeTarget, 1, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "resizableView", DebuggerGlobal_resizableView, 1, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "promiseFlags", DebuggerGlobal_promiseFlags, 1, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "resolvingFunction", DebuggerGlobal_resolvingFunction, 1, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "nativeState", DebuggerGlobal_nativeState, 1, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "checkpointModules", DebuggerGlobal_checkpointModules, 0, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "moduleIndexOf", DebuggerGlobal_moduleIndexOf, 1, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "nativeClass", DebuggerGlobal_nativeClass, 1, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "plainObjectData", DebuggerGlobal_plainObjectData, 1, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "sessionStorageState", DebuggerGlobal_sessionStorageState, 0, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "mutationObservers", DebuggerGlobal_mutationObservers, 0, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "customElementState", DebuggerGlobal_customElementState, 0, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "blobURLState", DebuggerGlobal_blobURLState, 0, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "checkpointWindows", DebuggerGlobal_checkpointWindows, 0, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "checkpointRealmOf", DebuggerGlobal_checkpointRealmOf, 1, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "checkpointStore", DebuggerGlobal_checkpointStore, 2, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "checkpointMade", DebuggerGlobal_checkpointMade, 1, 0) ||
        !JS_DefineFunction(cx, dbgGlobal, "makeInterface", DebuggerGlobal_makeInterface, 1, 0) || !JS_WrapValue(cx, &targetValue) ||
        !JS_DefineProperty(cx, dbgGlobal, "target", targetValue, 0)) {
      return false;
    }
    JS::CompileOptions copts(cx);
    copts.setFileAndLine("debugger-eval", 1);
    JS::SourceText<mozilla::Utf8Unit> text;
    if (!text.init(cx, src.data(), src.size(), JS::SourceOwnership::Borrowed)) return false;
    // (task 6faff) With `nursery`, a page whose GC heap is at least half that many bytes runs
    // `source` with a nursery as large as its heap, up to `nursery` bytes, then with the runtime's own
    // minimum again. Every minor GC traces all of the Debugger's wrappers (Debugger::
    // traceForMovingGC), one per object the checkpoint walk has reached, so at the nursery the walk's
    // garbage leaves (2 MiB) a 515,000-record page (a 40 MB heap) spent 1 s of a 4 s walk in minor
    // GCs of 5 ms each. A nursery that grows with the heap keeps their cost in step with the page; a
    // small page keeps its own, which costs it nothing in time or peak memory.
    uint32_t minNursery = JS_GetGCParameter(cx, JSGC_MIN_NURSERY_BYTES);
    uint32_t nursery = 0;
    if (args.length() > 1 && args[1].isNumber()) {
      double cap = std::min(args[1].toNumber(), double(JS_GetGCParameter(cx, JSGC_MAX_NURSERY_BYTES)));
      double heap = JS_GetGCParameter(cx, JSGC_BYTES);
      if (heap >= cap / 2 && std::min(heap, cap) > minNursery) nursery = uint32_t(std::min(heap, cap));
    }
    if (nursery) JS_SetGCParameter(cx, JSGC_MIN_NURSERY_BYTES, nursery);
    bool evaluated = JS::Evaluate(cx, copts, text, &result);
    if (nursery) JS_SetGCParameter(cx, JSGC_MIN_NURSERY_BYTES, minNursery);
    if (!evaluated) {
      JS::RootedValue error(cx);
      if (!JS_GetPendingException(cx, &error)) return false;
      JS_ClearPendingException(cx);
      result = error;
    }
    JS::RootedString str(cx, JS::ToString(cx, result));
    if (!str) return false;
    result.setString(str);
  }
  if (!JS_WrapValue(cx, &result)) return false;
  args.rval().set(result);
  return true;
}

// __mrtCheckpointMade(names, seed): CheckpointMade for this window's lazy group `names`, or for one
// name with its object `seed`, an object the window makes once (prelude.js's lazyGlobals, which takes
// it off the global)
NATIVE(Global_mrtCheckpointMade) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  bool isArray = false;
  if (!args.get(0).isObject() || !JS::IsArrayObject(cx, args[0], &isArray) || !isArray) return true;
  JS::RootedObject list(cx, &args[0].toObject());
  uint32_t length = 0;
  if (!JS::GetArrayLength(cx, list, &length)) return false;
  std::vector<std::string> names;
  for (uint32_t k = 0; k < length && k < 64; k++) {
    JS::RootedValue v(cx);
    std::string name;
    if (!JS_GetElement(cx, list, k, &v)) return false;
    if (!v.isString() || !ArgUTF8(cx, v, name)) return true;
    names.push_back(name);
  }
  JS::RootedObject seed(cx, args.get(1).isObject() ? &args[1].toObject() : nullptr);
  if (seed && names.size() != 1) return true;
  CheckpointMade(cx, global, names, seed);
  return true;
}

// ---- the standalone viewer's opt-in scripted frame policy (task 85de4, docs/viewer.md) ----
//
// An operator's policy script runs in a global of its own (its own compartment and zone) with only
// the ECMAScript standard classes: no DOM, no __mrt natives, no bridge, so no network, files,
// profile or page state. One per runtime process, made by the first install; the window globals of
// the process share it. Nothing but strings crosses: the facts go in as JSON parsed in its realm,
// the result comes out as JSON stringified there. Every run in it has a time budget, enforced by a
// watchdog thread that requests an interrupt at the deadline; the interrupt callback then ends the
// run uncatchably (returns false), so neither try/finally in the script nor a getter outlives it.
struct FramePolicyWatchdog {
  std::mutex lock;
  std::condition_variable wake;
  JSContext* cx = nullptr;
  bool armed = false;
  uint64_t generation = 0;
  std::chrono::steady_clock::time_point deadline;
  std::atomic<bool> expired{false};
};
// (never destroyed: its thread may still wait on it while the process exits)
static FramePolicyWatchdog* sPolicyWatchdog = nullptr;
struct FramePolicy {
  std::unique_ptr<JS::PersistentRootedObject> global, decide;
  std::string error;     // why the script could not be installed ("" once it is)
  int overruns = 0;      // runs that hit the budget; at kFramePolicyMaxOverruns the script is off
};
static FramePolicy* sFramePolicy = nullptr;
static const int kFramePolicyMaxOverruns = 3;
static const JSClass kFramePolicyGlobalClass = {"MrtFramePolicyGlobal", JSCLASS_GLOBAL_FLAGS, &JS::DefaultGlobalClassOps};

static bool FramePolicyInterrupt(JSContext* cx) {
  return !(sPolicyWatchdog && sPolicyWatchdog->cx == cx && sPolicyWatchdog->expired.load());
}
static void FramePolicyWatchdogLoop(FramePolicyWatchdog* w) {
  std::unique_lock<std::mutex> guard(w->lock);
  for (;;) {
    w->wake.wait(guard, [w] { return w->armed; });
    const uint64_t generation = w->generation;
    if (w->wake.wait_until(guard, w->deadline, [w, generation] { return !w->armed || w->generation != generation; })) continue;
    w->expired.store(true);
    JS_RequestInterruptCallback(w->cx);
    // (disarmed by the run's end, which clears `expired`)
    w->wake.wait(guard, [w, generation] { return !w->armed || w->generation != generation; });
  }
}
// Arms the watchdog for the run about to start: its deadline is `ms` from now. The first call
// starts the watchdog thread and adds the interrupt callback to `cx`.
static void FramePolicyArm(JSContext* cx, int ms) {
  if (!sPolicyWatchdog) {
    sPolicyWatchdog = new FramePolicyWatchdog();
    sPolicyWatchdog->cx = cx;
    JS_AddInterruptCallback(cx, FramePolicyInterrupt);
    std::thread(FramePolicyWatchdogLoop, sPolicyWatchdog).detach();
  }
  std::lock_guard<std::mutex> guard(sPolicyWatchdog->lock);
  sPolicyWatchdog->expired.store(false);
  sPolicyWatchdog->deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(ms);
  sPolicyWatchdog->generation++;
  sPolicyWatchdog->armed = true;
  sPolicyWatchdog->wake.notify_all();
}
// Disarms it at the run's end; returns whether the deadline passed during the run.
static bool FramePolicyDisarm() {
  std::lock_guard<std::mutex> guard(sPolicyWatchdog->lock);
  sPolicyWatchdog->armed = false;
  sPolicyWatchdog->generation++;
  sPolicyWatchdog->wake.notify_all();
  return sPolicyWatchdog->expired.exchange(false);
}
// After a failed run in the policy realm: "budget" when the watchdog ended it (no exception is
// pending then), else the exception's text, cleared.
static std::string FramePolicyFailure(JSContext* cx, bool expired) {
  if (expired && !JS_IsExceptionPending(cx)) return "budget";
  JS::RootedValue error(cx);
  if (!JS_GetPendingException(cx, &error)) return expired ? "budget" : "error";
  JS_ClearPendingException(cx);
  std::string text;
  if (!ArgUTF8(cx, error, text)) { JS_ClearPendingException(cx); text = "error"; }
  return text.substr(0, 200);
}

// __mrtFramePolicy(0, source, filename, budgetMs): installs the process's policy script, once (later
// calls return the first one's outcome): runs `source` in the policy global within budgetMs and
// looks up its decide function. Returns "" when it is installed, else why not.
// __mrtFramePolicy(1, factsJSON, budgetMs): decide(JSON.parse(factsJSON)), its result as
// JSON.stringify gives it, within budgetMs. Returns [kind, text]: ["ok", json] (json "undefined"
// for a result JSON cannot express), ["error", message], ["budget", ""] or ["off", why] (no script
// installed, or it overran its budget kFramePolicyMaxOverruns times).
NATIVE(Global_mrtFramePolicy) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  int32_t op = 0;
  if (!JS::ToInt32(cx, args.get(0), &op)) return false;
  std::string text;
  if (!ArgUTF8(cx, args.get(1), text)) return false;
  if (op == 0) {
    if (!sFramePolicy) {
      std::string filename;
      int32_t budget = 100;
      if (!ArgUTF8(cx, args.get(2), filename) || !JS::ToInt32(cx, args.get(3), &budget)) return false;
      sFramePolicy = new FramePolicy();
      JS::RealmOptions options;
      options.creationOptions().setNewCompartmentAndZone();
      JS::RootedObject global(cx, JS_NewGlobalObject(cx, &kFramePolicyGlobalClass, nullptr, JS::DontFireOnNewGlobalHook, options));
      if (!global) return false;
      JSAutoRealm ar(cx, global);
      if (!JS::InitRealmStandardClasses(cx)) return false;
      JS::CompileOptions copts(cx);
      copts.setFileAndLine(filename.c_str(), 1);
      JS::SourceText<mozilla::Utf8Unit> source;
      if (!source.init(cx, text.data(), text.size(), JS::SourceOwnership::Borrowed)) return false;
      JS::RootedValue ignored(cx);
      FramePolicyArm(cx, budget);
      const bool ran = JS::Evaluate(cx, copts, source, &ignored);
      const bool expired = FramePolicyDisarm();
      JS::RootedValue decide(cx);
      if (!ran) {
        sFramePolicy->error = "setup: " + FramePolicyFailure(cx, expired);
      } else if (!JS_GetProperty(cx, global, "decide", &decide)) {
        sFramePolicy->error = "setup: " + FramePolicyFailure(cx, false);
      } else if (!decide.isObject() || !JS::IsCallable(&decide.toObject())) {
        sFramePolicy->error = "setup: no decide function";
      } else {
        sFramePolicy->global = std::make_unique<JS::PersistentRootedObject>(cx, global);
        sFramePolicy->decide = std::make_unique<JS::PersistentRootedObject>(cx, &decide.toObject());
      }
    }
    JSString* s = JS_NewStringCopyUTF8N(cx, JS::UTF8Chars(sFramePolicy->error.data(), sFramePolicy->error.size()));
    if (!s) return false;
    args.rval().setString(s);
    return true;
  }
  int32_t budget = 5;
  if (!JS::ToInt32(cx, args.get(2), &budget)) return false;
  std::string kind = "ok", out;
  if (!sFramePolicy || !sFramePolicy->decide) {
    kind = "off";
    out = sFramePolicy ? sFramePolicy->error : "not installed";
  } else if (sFramePolicy->overruns >= kFramePolicyMaxOverruns) {
    kind = "off";
    out = "budget";
  } else {
    JSAutoRealm ar(cx, *sFramePolicy->global);
    JS::RootedValue fn(cx, JS::ObjectValue(**sFramePolicy->decide));
    JS::RootedString factsString(cx, JS_NewStringCopyUTF8N(cx, JS::UTF8Chars(text.data(), text.size())));
    if (!factsString) return false;
    FramePolicyArm(cx, budget);
    JS::RootedValue facts(cx), result(cx), json(cx);
    bool ok = JS_ParseJSON(cx, factsString, &facts);
    if (ok) {
      JS::RootedValueArray<1> argv(cx);
      argv[0].set(facts);
      ok = JS::Call(cx, JS::UndefinedHandleValue, fn, argv, &result);
    }
    std::u16string stringified;
    auto append = [](const char16_t* buf, uint32_t len, void* data) {
      static_cast<std::u16string*>(data)->append(buf, len);
      return true;
    };
    bool defined = false;
    if (ok) {
      JS::RootedObject replacer(cx);
      ok = JS_Stringify(cx, &result, replacer, JS::NullHandleValue, append, &stringified);
      defined = ok && !stringified.empty();
    }
    const bool expired = FramePolicyDisarm();
    if (!ok) {
      out = FramePolicyFailure(cx, expired);
      if (out == "budget") { kind = "budget"; out = ""; sFramePolicy->overruns++; }
      else kind = "error";
    } else if (!defined) {
      out = "undefined";
    } else {
      JS::RootedString s(cx, JS_NewUCStringCopyN(cx, stringified.data(), stringified.size()));
      JS::RootedValue v(cx, s ? JS::StringValue(s) : JS::UndefinedValue());
      if (!s || !ArgUTF8(cx, v, out)) return false;
    }
  }
  JS::RootedValueArray<2> pair(cx);
  JSString* k = JS_NewStringCopyZ(cx, kind.c_str());
  JSString* o = JS_NewStringCopyUTF8N(cx, JS::UTF8Chars(out.data(), out.size()));
  if (!k || !o) return false;
  pair[0].setString(k);
  pair[1].setString(o);
  JSObject* array = JS::NewArrayObject(cx, pair);
  if (!array) return false;
  args.rval().setObject(*array);
  return true;
}

// The interface of prototype slot `slot` (DefineInterface's name in InitGlobal and InitWorkerGlobal)
// and, in *aParent, the slot of the interface it inherits from (-1 for none). The worker kind slot is
// named by the worker global's class.
static const char* SlotInterface(int slot, int* aParent) {
  *aParent = -1;
  if (slot >= SLOT_HTML_INTERFACES && slot < SLOT_HTML_INTERFACES + HTML_INTERFACE_COUNT) {
    int parent = kHTMLInterfaceParents[slot - SLOT_HTML_INTERFACES];
    *aParent = parent < 0 ? SLOT_HTML_ELEMENT : SLOT_HTML_INTERFACES + parent;
    return kHTMLInterfaceNames[slot - SLOT_HTML_INTERFACES];
  }
  switch (slot) {
    case SLOT_EVENT_TARGET: return "EventTarget";
    case SLOT_WINDOW: *aParent = SLOT_EVENT_TARGET; return "Window";
    case SLOT_NODE: *aParent = SLOT_EVENT_TARGET; return "Node";
    case SLOT_ELEMENT: *aParent = SLOT_NODE; return "Element";
    case SLOT_HTML_ELEMENT: *aParent = SLOT_ELEMENT; return "HTMLElement";
    case SLOT_SVG_ELEMENT: *aParent = SLOT_ELEMENT; return "SVGElement";
    case SLOT_SVG_GRAPHICS_ELEMENT: *aParent = SLOT_SVG_ELEMENT; return "SVGGraphicsElement";
    case SLOT_SVG_A_ELEMENT: *aParent = SLOT_SVG_GRAPHICS_ELEMENT; return "SVGAElement";
    case SLOT_SVG_SVG_ELEMENT: *aParent = SLOT_SVG_GRAPHICS_ELEMENT; return "SVGSVGElement";
    case SLOT_SVG_SCRIPT_ELEMENT: *aParent = SLOT_SVG_ELEMENT; return "SVGScriptElement";
    case SLOT_SVG_TEXT_CONTENT_ELEMENT: *aParent = SLOT_SVG_GRAPHICS_ELEMENT; return "SVGTextContentElement";
    case SLOT_CHARACTER_DATA: *aParent = SLOT_NODE; return "CharacterData";
    case SLOT_TEXT: *aParent = SLOT_CHARACTER_DATA; return "Text";
    case SLOT_COMMENT: *aParent = SLOT_CHARACTER_DATA; return "Comment";
    case SLOT_CDATA_SECTION: *aParent = SLOT_TEXT; return "CDATASection";
    case SLOT_PROCESSING_INSTRUCTION: *aParent = SLOT_CHARACTER_DATA; return "ProcessingInstruction";
    case SLOT_DOCUMENT: *aParent = SLOT_NODE; return "Document";
    case SLOT_XML_DOCUMENT: *aParent = SLOT_DOCUMENT; return "XMLDocument";
    case SLOT_HTML_DOCUMENT: *aParent = SLOT_DOCUMENT; return "HTMLDocument";
    case SLOT_DOCUMENT_TYPE: *aParent = SLOT_NODE; return "DocumentType";
    case SLOT_DOCUMENT_FRAGMENT: *aParent = SLOT_NODE; return "DocumentFragment";
    case SLOT_SHADOW_ROOT: *aParent = SLOT_DOCUMENT_FRAGMENT; return "ShadowRoot";
    case SLOT_MUTATION_OBSERVER: return "MutationObserver";
    case SLOT_MUTATION_RECORD: return "MutationRecord";
    case SLOT_CUSTOM_ELEMENT_REGISTRY: return "CustomElementRegistry";
    case SLOT_WORKER_GLOBAL_SCOPE: *aParent = SLOT_EVENT_TARGET; return "WorkerGlobalScope";
    default: return nullptr;
  }
}

// __mrtRealmOf(value): the Object.prototype of the realm `value` was made in (seen through the
// engine's wrappers and a frame's WindowProxy), or null when that is the caller's realm or `value` is
// not an object (GAPS B286). prelude.js keys each window's realm record by its Object.prototype, and
// forwards an operation whose receiver belongs to another window to that window's member, so the
// objects it makes are that window's, as Gecko wraps a result in its receiver's global.
static bool Global_mrtRealmOf(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setNull();
  if (!args.get(0).isObject()) return true;
  JSObject* obj = js::ToWindowIfWindowProxy(js::UncheckedUnwrap(&args[0].toObject()));
  JSObject* global = JS::GetNonCCWObjectGlobal(obj);
  if (global == JS::CurrentGlobalOrNull(cx)) return true;
  JS::RootedObject proto(cx);
  {
    JSAutoRealm ar(cx, global);
    proto = JS::GetRealmObjectPrototype(cx);
    if (!proto) return false;
  }
  args.rval().setObject(*proto);
  return JS_WrapValue(cx, args.rval());
}

// __mrtImplements(value, name): whether `value` is a platform object the C++ layer made that
// implements interface `name` (Web IDL #implements, the receiver check of the members bridge.js
// writes, GAPS B147): a node of any window (its reflector's interface, by its kind and tag as
// ProtoSlotOf picks it, and the interfaces that one inherits from), a window, a worker's global, or
// a new EventTarget() (an EventTarget, also when a class extends it) or a window's customElements. Unlike instanceof it ignores
// the object's [[Prototype]], which script can change. The objects bridge.js makes are in its brand
// registry instead (prelude.js).
static bool Global_mrtImplements(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setBoolean(false);
  if (!args.get(0).isObject() || !args.get(1).isString()) return true;
  JSObject* obj = &args[0].toObject();
  if (js::IsCrossCompartmentWrapper(obj)) {
    obj = js::CheckedUnwrapStatic(obj);
    if (!obj) return true;
  }
  obj = js::ToWindowIfWindowProxy(obj);
  const JSClass* clasp = JS::GetClass(obj);
  int slot;
  const char* kind = nullptr;
  if (uint32_t node = ReflectorNode(obj)) slot = ProtoSlotOf(node);
  else if (clasp == &kGlobalClass) slot = SLOT_WINDOW;
  else if (clasp == &kEventTargetClass) slot = SLOT_EVENT_TARGET;
  else if (clasp == &kCustomElementRegistryClass) slot = SLOT_CUSTOM_ELEMENT_REGISTRY;
  else if (clasp == &kAttrClass) {
    // (a registry interface under Node's slot: native_attrs.h)
    slot = SLOT_NODE;
    kind = "Attr";
  }
  else if (clasp == &kEventClass) {
    // (an event: its interface and those it inherits, or one the JS added)
    JS::RootedObject event(cx, obj);
    bool yes = false;
    if (JS::GetCompartment(event) == js::GetContextCompartment(cx) && !EventImplements(cx, event, args[1], &yes)) return false;
    args.rval().setBoolean(yes);
    return true;
  } else if (clasp == &kAbortSignalClass) {
    // (a registry interface: AbortSignal, then EventTarget's slot)
    slot = SLOT_EVENT_TARGET;
    kind = "AbortSignal";
  } else if (clasp == &kAbortControllerClass) {
    slot = -1;
    kind = "AbortController";
  } else if (clasp == &kWorkerGlobalClass || clasp == &kSharedWorkerGlobalClass) {
    slot = SLOT_WORKER_GLOBAL_SCOPE;
    kind = clasp->name;
  } else if (clasp == &kRangeClass || clasp == &kStaticRangeClass) {
    // (registry interfaces: Range or StaticRange, the classes' names, then AbstractRange)
    JSLinearString* name = JS_EnsureLinearString(cx, args[1].toString());
    if (!name) return false;
    args.rval().setBoolean(JS_LinearStringEqualsAscii(name, clasp->name) || JS_LinearStringEqualsAscii(name, "AbstractRange"));
    return true;
  } else return true;
  JSLinearString* name = JS_EnsureLinearString(cx, args[1].toString());
  if (!name) return false;
  if (kind && JS_LinearStringEqualsAscii(name, kind)) {
    args.rval().setBoolean(true);
    return true;
  }
  for (int parent; slot >= 0; slot = parent) {
    const char* iface = SlotInterface(slot, &parent);
    if (iface && JS_LinearStringEqualsAscii(name, iface)) {
      args.rval().setBoolean(true);
      break;
    }
  }
  return true;
}

// The receiver check's TypeError for a native member called on what does not implement its interface,
// in Gecko's words (Errors.msg MSG_METHOD_THIS_DOES_NOT_IMPLEMENT_INTERFACE): "'get nodeType' called
// on an object that does not implement interface Node.". The member's name is the callee's ("get x"
// and "set x" for accessors); its interface is the one whose prototype in the callee's global holds
// it, looked for only on this path.
static bool ThrowNotImplementing(JSContext* cx, const JS::CallArgs& args) {
  JSObject* callee = &args.callee();
  JSFunction* fun = JS_GetObjectFunction(callee);
  JS::RootedString id(cx, fun ? JS_GetMaybePartialFunctionId(fun) : nullptr);
  JS::UniqueChars member = id ? JS_EncodeStringToUTF8(cx, id) : nullptr;
  if (!member) return ThrowTypeError(cx, "'this' is not a Node");
  const char* key = member.get();
  if (!strncmp(key, "get ", 4) || !strncmp(key, "set ", 4)) key += 4;
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  const char* iface = nullptr;
  JS::Rooted<mozilla::Maybe<JS::PropertyDescriptor>> desc(cx);
  for (int slot = SLOT_EVENT_TARGET; global && slot < SLOT_COUNT && !iface; slot++) {
    int parent;
    const char* name = SlotInterface(slot, &parent);
    JS::Value protoValue = JS::GetReservedSlot(global, slot);
    if (!name || !protoValue.isObject()) continue;
    JS::RootedObject proto(cx, &protoValue.toObject());
    if (!JS_GetOwnPropertyDescriptor(cx, proto, key, &desc)) return false;
    if (desc.isNothing()) continue;
    const JS::PropertyDescriptor& d = *desc;
    if ((d.hasGetter() && d.getter() == callee) || (d.hasSetter() && d.setter() == callee) ||
        (d.hasValue() && d.value().isObject() && &d.value().toObject() == callee)) {
      iface = name;
    }
  }
  if (!iface) iface = "Node";
  return ThrowTypeError(cx, "'%s' called on an object that does not implement interface %s.", member.get(), iface);
}

// __mrtWorkerScope.giveTurn(ms): in the middle of a script that waits for a request, lets the page
// and the other workers run for `ms` (worker.rs mrt_worker_give_turn). True when it is this worker's
// turn again; false once the worker was terminated, for the caller to cancel its request and call
// this again, which ends the script uncatchably, and every later one.
// (not timed: the wait is not the script's)
static bool WorkerScope_giveTurn(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  double ms = args.get(0).isNumber() ? args.get(0).toNumber() : 0;
  int32_t ended;
  {
    OutsideScript waiting;
    ended = mrt_worker_give_turn(tJs->host, ms);
  }
  if (ended == 2) {
    tJs->workerEnded = true;
    tJs->workerStopped = true;
    js::StopDrainingJobQueue(cx);
    JS_RequestInterruptCallback(cx);
    return false;
  }
  args.rval().setBoolean(ended == 0);
  return true;
}

static const JSFunctionSpec kWorkerScopeFns[] = {
    JS_FN("runScript", WorkerScope_runScript, 3, 0),
    JS_FN("giveTurn", WorkerScope_giveTurn, 1, 0),
    JS_FS_END};

// The worker's global: its interfaces, the natives its JS half uses, `self`. `kind` is its own
// interface, DedicatedWorkerGlobalScope or SharedWorkerGlobalScope.
static bool InitWorkerGlobal(JSContext* cx, JS::HandleObject global, const char* kind) {
  if (!DefineInterface(cx, global, "EventTarget", SLOT_EVENT_TARGET, -1, nullptr, nullptr, nullptr, nullptr,
                       EventTarget_constructor) ||
      !DefineInterface(cx, global, "WorkerGlobalScope", SLOT_WORKER_GLOBAL_SCOPE, SLOT_EVENT_TARGET, nullptr, nullptr) ||
      !DefineInterface(cx, global, kind, SLOT_WORKER_KIND_SCOPE, SLOT_WORKER_GLOBAL_SCOPE, nullptr, nullptr)) {
    return false;
  }
  if (!JS_DefineFunction(cx, global, "__mrtRejectionTask", Global_mrtRejectionTask, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtEnterCallback", Global_mrtEnterCallback, 0, 0) ||
      !JS_DefineFunction(cx, global, "__mrtLeaveCallback", Global_mrtLeaveCallback, 0, 0) ||
      !JS_DefineFunction(cx, global, "__mrtBridge", Global_mrtBridge, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtCheckpointServicesOrigin", Global_mrtCheckpointServicesOrigin, 0, 0) ||
      !JS_DefineFunction(cx, global, "__mrtCheckpointBridge", Global_mrtCheckpointBridge, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtMirrorTake", Global_mrtMirrorTake, 0, 0) ||
      !JS_DefineFunction(cx, global, "__mrtModuleScript", Global_mrtModuleScript, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtModuleImports", Global_mrtModuleImports, 4, 0) ||
      !JS_DefineFunction(cx, global, "__mrtModuleStats", Global_mrtModuleStats, 0, 0) ||
      !JS_DefineFunction(cx, global, "__mrtWorkerOut", Global_mrtWorkerOut, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtReportException", Global_mrtReportException, 3, 0) ||
      !JS_DefineFunction(cx, global, "__mrtCallListener", Global_mrtCallListener, 5, 0) ||
      !JS_DefineFunction(cx, global, "__mrtInvoke", Global_mrtInvoke, 6, 0) ||
      !JS_DefineFunction(cx, global, "__mrtDebuggerEval", Global_mrtDebuggerEval, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtBlobURL", Global_mrtBlobURL, 6, 0) ||
      !JS_DefineFunction(cx, global, "__mrtIntegrity", Global_mrtIntegrity, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtCompression", Global_mrtCompression, 4, 0) ||
      !JS_DefineFunction(cx, global, "__mrtEncode", Global_mrtEncode, 3, 0) ||
      !JS_DefineFunction(cx, global, "__mrtBtoa", Global_mrtBtoa, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtAtob", Global_mrtAtob, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtEncodeUTF8", Global_mrtEncodeUTF8, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtDecodeUTF8", Global_mrtDecodeUTF8, 3, 0) ||
      !JS_DefineFunction(cx, global, "__mrtURL", Global_mrtURL, 4, 0) ||
      !JS_DefineFunction(cx, global, "__mrtImplements", Global_mrtImplements, 2, 0) ||
      !JS_DefineFunction(cx, global, "__mrtRealmOf", Global_mrtRealmOf, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtFunctionName", Global_mrtFunctionName, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtGuard", Global_mrtGuard, 4, 0) ||
      !JS_DefineFunction(cx, global, "__mrtIsGuard", Global_mrtIsGuard, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtIsNativeFunction", Global_mrtIsNativeFunction, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtImmutablePrototype", Global_mrtImmutablePrototype, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtPiece", Global_mrtPiece, 1, 0) ||
      !JS_DefineFunction(cx, global, "__mrtInterfaceObject", Global_mrtInterfaceObject, 3, 0) ||
      !JS_DefineFunction(cx, global, "__mrtNativeInterface", Global_mrtNativeInterface, 1, 0) ||
      !DefineAbortAdapters(cx, global) || !DefineEventAdapters(cx, global)) {
    return false;
  }
  if (!DefineBindingProbe(cx, global)) return false;
  JS::RootedObject scope(cx, JS_NewPlainObject(cx));
  if (!scope || !JS_DefineFunctions(cx, scope, kWorkerScopeFns) ||
      !JS_DefineProperty(cx, global, "__mrtWorkerScope", scope, 0)) {
    return false;
  }
  JS::RootedObject proto(cx, &JS::GetReservedSlot(global, SLOT_WORKER_KIND_SCOPE).toObject());
  if (!JS_SetPrototype(cx, global, proto)) return false;
  JS::RootedObject console(cx, JS_NewPlainObject(cx));
  if (!console || !JS_DefineFunctions(cx, console, kConsoleFns) ||
      !JS_DefineProperty(cx, global, "console", console, 0)) {
    return false;
  }
  JS::RootedValue self(cx, JS::ObjectValue(*global));
  return JS_DefineProperty(cx, global, "self", self, JSPROP_ENUMERATE);
}

MrtJs* mrt_js_new_worker(void* host, const MrtGlobalOptions* worker, int shared) {
  // JS_Init ran when the page's context was made, on the page's thread (mrt_js_new)
  auto js = std::make_unique<MrtJs>();
  js->host = host;
  js->cx = JS_NewContext(JS::DefaultHeapMaxBytes);
  if (!js->cx || !js::UseInternalJobQueues(js->cx) || !JS::InitSelfHostedCode(js->cx)) return nullptr;
  tJs = js.get();
  js->worker = true;
  JSContext* cx = js->cx;
  // as the page's (mrt_js_new); Gecko's workers have no cap either (javascript.options.mem.max, -1)
  JS_SetGCParameter(cx, JSGC_MAX_BYTES, 0xffffffff);
  JS::SetPromiseRejectionTrackerCallback(cx, RejectionTracker, nullptr);
  JS_InitDestroyPrincipalsCallback(cx, DestroyPrincipals);
  JS_SetSecurityCallbacks(cx, &kSecurityCallbacks);
  // WebAssembly.compileStreaming and instantiateStreaming (Gecko's InitWasmStreaming callbacks)
  JS::InitConsumeStreamCallback(cx, ConsumeStream, ReportStreamError);
  // the module loader, for a module worker and import() (WorkerModuleLoader)
  JS::SetModuleLoadHook(JS_GetRuntime(cx), HostLoadImportedModule);
  JS::SetModuleMetadataHook(JS_GetRuntime(cx), HostPopulateImportMeta);
  JS::SetScriptPrivateReferenceHooks(JS_GetRuntime(cx), HostAddRefScriptFetchInfo, HostReleaseScriptFetchInfo);
  js::SetScriptEnvironmentPreparer(cx, &sEnvironmentPreparer);
  JS::RootedObject global(cx, CreateNativeGlobal(cx, worker, nullptr, shared ? &kSharedWorkerGlobalClass : &kWorkerGlobalClass));
  if (!global) return nullptr;
  js->global = std::make_unique<JS::PersistentRootedObject>(cx, global);
  JS_AddExtraGCRootsTracer(cx, TracePreserved, js.get());
  JS_AddWeakPointerZonesCallback(cx, SweepCache, js.get());
  JS::EnterRealm(cx, global);
  if (!InitWorkerGlobal(cx, global, shared ? "SharedWorkerGlobalScope" : "DedicatedWorkerGlobalScope") || !DefineWindowSecurityProperties(cx, global, worker->cross_origin_isolated != 0)) {
    fprintf(stderr, "mrt-js: setting up the worker's global failed\n");
    return nullptr;
  }
  WatchSlowScripts(js.get());
  return js.release();
}

// ---- Same-origin frames (DESIGN, "Same-origin frames: the build plan", S2 and S4) ----
//
// A frame element inserted into a document that has a window gets a window of its own: its initial
// about:blank document and a global with the parent's origin, in the page's zone and compartment
// (SelectZone), set up as the page's (InitGlobal, then prelude.js and bridge.js, which share their
// per-node state and the event loop with the page's through __mrtShared). Gecko: nsGenericHTMLFrameElement::
// BindToTree, nsFrameLoader::LoadFrame and the docshell's initial document. Removing the element
// closes the window and every window inside it (nsFrameLoader::Destroy).

static void ReportPending(MrtJs* js);

void mrt_js_set_window_script(MrtJs* js, int32_t which, const char* src, size_t len) {
  (which == 0 ? js->preludeSource : js->bridgeSource).assign(src, len);
  (which == 0 ? js->preludeStencil : js->bridgeStencil) = nullptr;
}

// Evaluate the window script `src` in the current realm from its stencil in `aStencil`, compiled
// at the first use; what it throws is reported.
static bool EvaluateWindowScript(JSContext* cx, const std::string& src, const char* filename, RefPtr<JS::Stencil>& aStencil) {
  if (src.empty()) return true;
  JS::CompileOptions options(cx);
  options.setFileAndLine(filename, 1);
  if (!aStencil) {
    JS::SourceText<mozilla::Utf8Unit> text;
    if (text.init(cx, src.data(), src.size(), JS::SourceOwnership::Borrowed)) aStencil = JS::CompileGlobalScriptToStencil(cx, options, text);
  }
  JS::RootedValue rval(cx);
  JS::InstantiateOptions instantiate(options);
  JS::RootedScript script(cx, aStencil ? JS::InstantiateGlobalStencil(cx, instantiate, aStencil, nullptr) : nullptr);
  if (!script || !JS_ExecuteScript(cx, script, &rval)) {
    tJs->errors++;
    ReportPending(tJs);
    return false;
  }
  return true;
}

// Call `__mrt.<name>(args...)` of `global`, in its realm; what it throws is reported.
static void CallWindowHook(JSContext* cx, JS::HandleObject global, const char* name, const JS::HandleValueArray& args) {
  JSAutoRealm ar(cx, global);
  JS::RootedValue mrt(cx), fn(cx), rval(cx);
  if (!JS_GetProperty(cx, global, "__mrt", &mrt) || !mrt.isObject()) return;
  JS::RootedObject mrtObj(cx, &mrt.toObject());
  if (!JS_GetProperty(cx, mrtObj, name, &fn) || !fn.isObject()) return;
  JS::RootedValueVector wrapped(cx);
  for (size_t i = 0; i < args.length(); i++) {
    JS::RootedValue v(cx, args[i]);
    if (!JS_WrapValue(cx, &v) || !wrapped.append(v)) return;
  }
  if (!JS_CallFunctionValue(cx, mrtObj, fn, wrapped, &rval)) {
    tJs->errors++;
    ReportPending(tJs);
  }
}

// Whether `aNode` is an HTML iframe or legacy frame: the elements that get a browsing context of
// their own (nsGenericHTMLFrameElement, the base of HTMLIFrameElement and HTMLFrameElement).
static bool IsFrameElement(uint32_t aNode) {
  if (mrt_dom_kind(tJs->host, aNode) != KIND_ELEMENT) return false;
  const char* s;
  size_t len;
  if (mrt_dom_name(tJs->host, aNode, &s, &len) != NS_HTML) return false;
  std::string_view name(s, len);
  return name == "iframe" || name == "frame";
}

// Whether `aNode` is an HTML iframe: the frame element with srcdoc and loading (HTMLIFrameElement's
// AfterMaybeChangeAttr); a legacy frame navigates on src only.
static bool IsIFrameElement(uint32_t aNode) {
  const char* s;
  size_t len;
  return mrt_dom_kind(tJs->host, aNode) == KIND_ELEMENT && mrt_dom_name(tJs->host, aNode, &s, &len) == NS_HTML &&
         std::string_view(s, len) == "iframe";
}

// The window of frame element `aFrame`, open, or null.
static MrtJs::FrameWindow* OpenWindowOfFrame(uint32_t aFrame) {
  for (auto& w : tJs->windows)
    if (w.frame == aFrame && !w.closed) return &w;
  return nullptr;
}

// The document at the shadow-including root of `aNode`, if it has a window: where a frame inserted
// under it gets one (Gecko loads frames in any document with a browsing context).
static uint32_t WindowDocumentOfTree(uint32_t aNode) {
  while (uint32_t parent = mrt_dom_link(tJs->host, aNode, LINK_SHADOW_INCLUDING_PARENT)) aNode = parent;
  return mrt_dom_kind(tJs->host, aNode) == KIND_DOCUMENT && WindowGlobalForDoc(aNode) ? aNode : 0;
}

// (task 5da5c) The checkpoint baseline of a window just made on a page opted in to checkpoints: the
// baseline script run through the window's __mrtDebuggerEval, its result kept with the window (an
// empty string when it failed, which refuses a later save). Runs before any page code in the window,
// as checkpoint::prepare runs before the page's.
static void RecordWindowBaseline(JSContext* cx, JS::HandleObject global, MrtJs::FrameWindow& w) {
  MrtJs* js = tJs;
  size_t index = size_t(&w - js->windows.data());
  std::string result;
  {
    JSAutoRealm ar(cx, global);
    JS::RootedValue fn(cx), rval(cx);
    JS::RootedString src(cx, JS_NewStringCopyN(cx, js->checkpointWindowScript.data(), js->checkpointWindowScript.size()));
    JS::RootedValueArray<1> argv(cx);
    if (src) argv[0].setString(src);
    if (!src || !JS_GetProperty(cx, global, "__mrtDebuggerEval", &fn) || !JS::Call(cx, global, fn, argv, &rval) ||
        !ArgUTF8(cx, rval, result)) {
      JS_ClearPendingException(cx);
      result.clear();
    }
  }
  // (`windows` may have grown meanwhile)
  js->windows[index].checkpointBaseline = std::move(result);
}

// A window for frame `aFrame` with document `aDoc` and a global of `aOrigin` (its own compartment
// unless a window of that origin exists, SelectZone), the bindings' JS half evaluated in it. A root
// window (no frame here) is laid out at `aWidth` by `aHeight`; a frame's size comes from its parent's
// layout.
// `aWindowProxy`: the window gets a WindowProxy (a frame's initial about:blank, CreateFrameWindow).
static JSObject* CreateWindowGlobal(JSContext* cx, uint32_t aFrame, uint32_t aDoc, const std::string& aOrigin, bool aSecure,
                                    bool aIsolated, int32_t aWidth = 300, int32_t aHeight = 150, bool aWindowProxy = false) {
  MrtJs* js = tJs;
  MrtGlobalOptions options = {aOrigin.data(), aOrigin.size(), aSecure ? 1 : 0, aIsolated ? 1 : 0};
  JS::RootedObject global(cx, CreateNativeGlobal(cx, &options, *js->global));
  if (!global) return nullptr;
  js->windows.push_back({aDoc, aFrame, std::make_unique<JS::PersistentRootedObject>(cx, global), false, ++js->windowsCreated});
  // its document's layout, before bridge.js reads its viewport
  mrt_dom_window_opened(js->host, aDoc, aFrame, aWidth, aHeight);
  // the page's shared state, for prelude.js and bridge.js
  JS::RootedValue shared(cx);
  {
    JS::RootedObject page(cx, *js->global);
    JSAutoRealm ar(cx, page);
    JS::RootedValue mrt(cx);
    if (!JS_GetProperty(cx, page, "__mrt", &mrt) || !mrt.isObject()) return nullptr;
    JS::RootedObject mrtObj(cx, &mrt.toObject());
    if (!JS_GetProperty(cx, mrtObj, "shared", &shared)) return nullptr;
  }
  JSAutoRealm ar(cx, global);
  if (aWindowProxy && !CreateWindowProxy(cx, global)) return nullptr;
  if (!JS_WrapValue(cx, &shared) || !InitGlobal(cx, global, aDoc) ||
      !DefineWindowSecurityProperties(cx, global, aIsolated) ||
      !JS_DefineProperty(cx, global, "__mrtShared", shared, 0)) {
    return nullptr;
  }
  EvaluateWindowScript(cx, js->preludeSource, "prelude.js", js->preludeStencil);
  EvaluateWindowScript(cx, js->bridgeSource, "bridge.js", js->bridgeStencil);
  if (MrtJs::FrameWindow* w = FrameWindowOf(global)) {
    w->initialDoc = aDoc;
    if (!js->checkpointWindowScript.empty()) RecordWindowBaseline(cx, global, *w);
  }
  return global;
}

// Whether frame element `aFrame` is an iframe with a sandbox attribute without allow-same-origin: its
// documents get opaque origins (bridge.js's sandboxesOrigin, which also looks at the windows above).
static bool SandboxesOrigin(uint32_t aFrame) {
  const char* s;
  size_t len;
  if (!IsIFrameElement(aFrame) || !mrt_dom_get_attr_ns(tJs->host, aFrame, "", 0, "sandbox", 7, &s, &len)) return false;
  static constexpr std::string_view kSpaces = "\t\n\f\r ", kToken = "allow-same-origin";
  std::string_view tokens(s, len);
  while (true) {
    size_t start = tokens.find_first_not_of(kSpaces);
    if (start == std::string_view::npos) return true;
    tokens.remove_prefix(start);
    std::string_view token = tokens.substr(0, tokens.find_first_of(kSpaces));
    if (token.size() == kToken.size() && strncasecmp(token.data(), kToken.data(), kToken.size()) == 0) return false;
    tokens.remove_prefix(token.size());
  }
}

// A frame's window: its initial about:blank, of its parent's origin, or of an opaque one if the frame
// is sandboxed so (a sandboxed parent's origin is opaque already).
static bool CreateFrameWindow(JSContext* cx, uint32_t aFrame) {
  MrtJs* js = tJs;
  JS::RootedObject parent(cx, WindowGlobalForDoc(mrt_dom_node_document(js->host, aFrame)));
  if (!parent) return true;
  auto* principal = static_cast<MrtPrincipals*>(JS::GetRealmPrincipals(JS::GetObjectRealmOrNull(parent)));
  std::string origin = principal && !SandboxesOrigin(aFrame) ? principal->origin : std::string("null");
  bool isolated = false;
  {
    JSAutoRealm ar(cx, parent);
    JS::RootedValue v(cx);
    if (JS_GetProperty(cx, parent, "crossOriginIsolated", &v)) isolated = JS::ToBoolean(v);
  }
  uint32_t doc = mrt_dom_create_blank_document(js->host);
  return CreateWindowGlobal(cx, aFrame, doc, origin, JS::GetIsSecureContext(JS::GetObjectRealmOrNull(parent)), isolated, 300, 150,
                            true) != nullptr;
}

static bool IsHTMLInput(uint32_t aNode) {
  const char* s;
  size_t len;
  return mrt_dom_kind(tJs->host, aNode) == KIND_ELEMENT && mrt_dom_name(tJs->host, aNode, &s, &len) == NS_HTML &&
         std::string_view(s, len) == "input";
}

// Whether `aNode` loads its src as an image: an <img> or an <input type=image>.
static bool IsImageElement(uint32_t aNode) {
  if (mrt_dom_kind(tJs->host, aNode) != KIND_ELEMENT) return false;
  const char* s;
  size_t len;
  if (mrt_dom_name(tJs->host, aNode, &s, &len) != NS_HTML) return false;
  std::string_view name(s, len);
  if (name == "img") return true;
  return name == "input" && mrt_dom_get_attr_ns(tJs->host, aNode, "", 0, "type", 4, &s, &len) && len == 5 &&
         strncasecmp(s, "image", 5) == 0;
}

// Calls __mrt.imageSrcChanged(aElement, aForce) (bridge.js) of the window of the element's document. An
// image in a document without a window loads nothing (Document::ShouldLoadImages).
static void CallImageSrcChanged(uint32_t aElement, bool aForce) {
  JSContext* cx = tJs->cx;
  JS::RootedObject global(cx, WindowGlobalForDoc(mrt_dom_node_document(tJs->host, aElement)));
  JS::RootedValueArray<2> args(cx);
  if (!global || !Wrap(cx, aElement, args[0])) return;
  args[1].setBoolean(aForce);
  CallWindowHook(cx, global, "imageSrcChanged", args);
}

// An image's src was set or removed by script, in or out of the document (HTMLImageElement::
// AfterMaybeChangeAttr and AfterSetAttr, HTMLInputElement::AfterSetAttr). An <img> loads again when its
// src is set to the value it has (OnAttrSetButNotChanged), an input does not.
static void ImageSrcChanged(uint32_t aElement, bool aSameValue) {
  if (IsImageElement(aElement) && !(aSameValue && IsHTMLInput(aElement))) CallImageSrcChanged(aElement, true);
}

// An input became or stopped being an image input (HTMLInputElement::HandleTypeChange): its image loads
// or its requests are cancelled.
static void ImageInputTypeChanged(uint32_t aElement) { CallImageSrcChanged(aElement, false); }

// Whether `aNode` is an HTML <video> or <audio> (HTMLMediaElement); with `aSource`, a <source> too.
static bool IsMediaElement(uint32_t aNode, bool aSource = false) {
  if (mrt_dom_kind(tJs->host, aNode) != KIND_ELEMENT) return false;
  const char* s;
  size_t len;
  if (mrt_dom_name(tJs->host, aNode, &s, &len) != NS_HTML) return false;
  std::string_view name(s, len);
  return name == "video" || name == "audio" || (aSource && name == "source");
}

// A media element's src attribute was set or removed by script (HTMLMediaElement::AfterSetAttr
// calls DoLoad when a value is set, in or out of the document): the window of its document gets
// __mrt.mediaSrcChanged (bridge.js), which runs the load. None for a document without a window.
static void MediaSrcChanged(uint32_t aElement) {
  if (!IsMediaElement(aElement)) return;
  JSContext* cx = tJs->cx;
  JS::RootedObject global(cx, WindowGlobalForDoc(mrt_dom_node_document(tJs->host, aElement)));
  JS::RootedValue el(cx);
  if (!global || !Wrap(cx, aElement, &el)) return;
  CallWindowHook(cx, global, "mediaSrcChanged", JS::HandleValueArray(el));
}

// Tells the window `aParent` that its frame element `aFrame` (`aElement`) was inserted and has its first
// window. That window reads its name off the element (bridge.js, contextNames), which one of an opaque
// origin cannot reach, so the parent gives it the name.
static void TellFrameInserted(JSContext* cx, uint32_t aFrame, JS::HandleObject aParent, JS::HandleValue aElement) {
  JS::HandleValueArray args(aElement);
  MrtJs::FrameWindow* w = OpenWindowOfFrame(aFrame);
  MrtPrincipals* principal = w ? PrincipalOf(*w->global) : nullptr;
  if (principal && principal->origin == "null") CallWindowHook(cx, aParent, "frameNameChanged", args);
  CallWindowHook(cx, aParent, "frameInserted", args);
}

// After `aRoot` was inserted: every frame element in its subtree (shadow trees included) that is in a
// document with a window gets one, then its parent window's __mrt.frameInserted (the load event of
// the initial about:blank, or the frame's src or srcdoc load). Each <img> and image input in it goes to the
// window's __mrt.imageInserted: the parser's and innerHTML's images load from here, as their src was set
// without script (Gecko queues an <img>'s image task when the parser sets src; an input loads in BindToTree).
// Each <video>, <audio> and
// <source> goes to __mrt.mediaInserted, for the same reason (the parser's SetAttr runs DoLoad), and
// as a <source> inserted into a media element with no source starts its resource selection.
static void FramesInserted(JSContext* cx, uint32_t aRoot) {
  if (!WindowDocumentOfTree(aRoot)) return;
  bool defer = tJs->deferringFrames;
  if (defer) tJs->deferredFrameRoots.push_back(aRoot);
  std::vector<uint32_t> inserted, images, media;
  for (uint32_t n = aRoot; n; n = NextInSubtree(n, aRoot)) {
    if (IsFrameElement(n)) {
      if (!defer && !OpenWindowOfFrame(n) && CreateFrameWindow(cx, n)) inserted.push_back(n);
    } else if (IsImageElement(n)) {
      images.push_back(n);
    } else if (IsMediaElement(n, true)) {
      media.push_back(n);
    }
  }
  if (!images.empty() || !media.empty()) {
    JS::RootedObject global(cx, WindowGlobalForDoc(mrt_dom_node_document(tJs->host, aRoot)));
    JS::RootedValue el(cx);
    for (uint32_t image : images) {
      if (global && Wrap(cx, image, &el)) CallWindowHook(cx, global, "imageInserted", JS::HandleValueArray(el));
    }
    for (uint32_t m : media) {
      if (global && Wrap(cx, m, &el)) CallWindowHook(cx, global, "mediaInserted", JS::HandleValueArray(el));
    }
  }
  for (uint32_t frame : inserted) {
    JS::RootedObject parent(cx, WindowGlobalForDoc(mrt_dom_node_document(tJs->host, frame)));
    JS::RootedValue el(cx);
    if (!parent || !Wrap(cx, frame, &el)) continue;
    TellFrameInserted(cx, frame, parent, el);
  }
}

// A frame element's src or srcdoc changed while it has a window: it navigates (Gecko's
// nsGenericHTMLFrameElement::AfterSetAttr calls LoadSrc): the parent window's __mrt.frameSrcChanged.
// A src changed while an iframe has a srcdoc does nothing.
// Its name, set or removed: the frame's browsing-context name becomes it (AfterSetAttr's
// BrowsingContext::SetName): the parent window's __mrt.frameNameChanged. Its loading attribute, set
// or removed: a lazy navigation may be released (HTMLIFrameElement::AfterSetAttr's StopLazyLoading):
// the parent window's __mrt.frameLoadingChanged.
static void FrameAttributeChanged(uint32_t aElement, const std::string& aName) {
  if (!IsFrameElement(aElement) || !OpenWindowOfFrame(aElement)) return;
  if ((aName == "srcdoc" || aName == "loading") && !IsIFrameElement(aElement)) return;
  if (aName == "src" && IsIFrameElement(aElement) && OldAttr(aElement, "srcdoc")) return;
  JSContext* cx = tJs->cx;
  JS::RootedObject parent(cx, WindowGlobalForDoc(mrt_dom_node_document(tJs->host, aElement)));
  JS::RootedValue el(cx);
  if (!parent || !Wrap(cx, aElement, &el)) return;
  const char* hook = aName == "name" ? "frameNameChanged" : aName == "loading" ? "frameLoadingChanged" : "frameSrcChanged";
  CallWindowHook(cx, parent, hook, JS::HandleValueArray(el));
}

// The srcdoc of iframe `aElement` is about to change: the parent window's __mrt.frameSrcdocWillChange keeps
// the text of the document that the frame has, which going back to it needs (GAPS B673).
static void FrameSrcdocWillChange(uint32_t aElement) {
  if (!IsIFrameElement(aElement) || !OpenWindowOfFrame(aElement)) return;
  JSContext* cx = tJs->cx;
  JS::RootedObject parent(cx, WindowGlobalForDoc(mrt_dom_node_document(tJs->host, aElement)));
  JS::RootedValue el(cx);
  if (!parent || !Wrap(cx, aElement, &el)) return;
  CallWindowHook(cx, parent, "frameSrcdocWillChange", JS::HandleValueArray(el));
}

// Frame element `aFrame` left its document: its embedding window's __mrt.frameRemoved (bridge.js
// ends the frame's runtime when its document runs in another one).
static void FrameRemoved(uint32_t aFrame) {
  JSContext* cx = tJs->cx;
  JS::RootedObject parent(cx, WindowGlobalForDoc(mrt_dom_node_document(tJs->host, aFrame)));
  JS::RootedValue el(cx);
  if (!parent || !Wrap(cx, aFrame, &el)) return;
  CallWindowHook(cx, parent, "frameRemoved", JS::HandleValueArray(el));
}

// Closes the windows of the frames in document `aDoc`, which goes (`aRemoved`: CloseWindow's).
static void CloseFramesOf(uint32_t aDoc, bool aRemoved = false) {
  MrtJs* js = tJs;
  for (size_t i = 0; i < js->windows.size(); i++) {
    if (!js->windows[i].closed && js->windows[i].frame && mrt_dom_node_document(js->host, js->windows[i].frame) == aDoc) CloseWindow(i, aRemoved);
  }
}

// Close window `aIndex` and the windows of the frames in its document; its __mrt.windowClosed ends
// the cross-origin frames it opened (B249), as their browsing contexts are its descendants.
// `aRemoved`: its frame was removed, so that its document may have events left (FireFramesRemoved).
static void CloseWindow(size_t aIndex, bool aRemoved) {
  MrtJs* js = tJs;
  if (js->windows[aIndex].closed) return;
  js->windows[aIndex].closed = true;
  js->windows[aIndex].ending = aRemoved;
  uint32_t doc = js->windows[aIndex].doc;
  StopParser(doc);  // (Document::StopDocumentLoad, from the document viewer's Stop)
  mrt_dom_window_closed(js->host, doc);
  CloseFramesOf(doc, aRemoved);
  // (`windows` grows only when a window is created, never in these hooks; the global is rooted)
  JSContext* cx = js->cx;
  JS::RootedObject global(cx, *js->windows[aIndex].global);
  JS::RootedValue removed(cx, JS::BooleanValue(aRemoved));
  CallWindowHook(cx, global, "windowClosed", JS::HandleValueArray(removed));
}

// The last events of the documents of removed frames (bridge.js's framesRemoved), once the DOM operation
// is over: Gecko's nsFrameLoader::Destroy waits until scripts may run (B562).
static void FireFramesRemoved(JSContext* cx) {
  tJs->framesRemoved = false;
  JS::RootedObject global(cx, *tJs->global);
  std::vector<size_t> ending;
  for (size_t i = 0; i < tJs->windows.size(); i++) {
    if (tJs->windows[i].ending) ending.push_back(i);
  }
  CallWindowHook(cx, global, "framesRemoved", JS::HandleValueArray::empty());
  // (`windows` only grows; a frame that a listener removed meanwhile ended in a call of its own)
  for (size_t i : ending) tJs->windows[i].ending = false;
}

// Before `aChild` is removed: the windows of the frame elements in its subtree, to close after.
static std::vector<size_t> FramesIn(uint32_t aChild) {
  std::vector<size_t> out;
  for (size_t i = 0; i < tJs->windows.size(); i++) {
    if (tJs->windows[i].closed) continue;
    for (uint32_t n = tJs->windows[i].frame; n; n = mrt_dom_link(tJs->host, n, LINK_SHADOW_INCLUDING_PARENT)) {
      if (n == aChild) {
        out.push_back(i);
        break;
      }
    }
  }
  return out;
}

// The frames of the window whose document is `aDoc` (window.frames), in the order their windows were
// made, as Gecko's WindowContext lists its child BrowsingContexts (NonSyntheticLightDOMChildAt): not
// tree order, so a frame moved with moveBefore keeps its index. Frames in shadow trees are not in it.
static std::vector<MrtJs::FrameWindow*> ChildWindows(uint32_t aDoc) {
  std::vector<MrtJs::FrameWindow*> out;
  if (tJs->windows.empty()) return out;
  for (uint32_t n = aDoc; n; ) {
    if (IsFrameElement(n))
      if (auto* w = OpenWindowOfFrame(n)) out.push_back(w);
    // the next node in tree order, not into shadow trees
    if (uint32_t c = FirstChild(n)) { n = c; continue; }
    while (n && n != aDoc && !NextSibling(n)) n = ParentNode(n);
    if (!n || n == aDoc) break;
    n = NextSibling(n);
  }
  std::stable_sort(out.begin(), out.end(), [](auto* a, auto* b) { return a->creation < b->creation; });
  return out;
}

// A window as a script passed it: its global, through the engine's wrapper between compartments and
// its WindowProxy (UncheckedUnwrap stops at a WindowProxy)
static JSObject* UnwrapWindow(JSObject* aWindow) { return js::ToWindowIfWindowProxy(js::UncheckedUnwrap(aWindow)); }

static bool SetGlobal(JSContext* cx, JSObject* aGlobal, JS::MutableHandleValue rval) {
  if (!aGlobal) {
    rval.setNull();
    return true;
  }
  rval.setObject(*js::ToWindowProxyIfWindow(aGlobal));
  return JS_WrapValue(cx, rval);
}

// __mrtWindows(op, ...): the window relations the prelude defines window.parent, top, frameElement,
// frames and length, and the frame element's contentWindow and contentDocument with. The current
// window is the caller's global. op 0 (element): its window or null; 1 (element): its document or
// null; 2: the parent window (the window itself at the top); 3: the frame element or null; 4: the
// frames, an array in tree order; 5 (window): whether it is closed; 6 (element, html): the frame
// navigates to a document parsed from `html`, in the same window (from its initial about:blank, as
// Gecko reuses the inner window), returns the document; 7: the top window; 8 (document, parsed): the
// document takes the parsed one's compatibility mode (document.write); 9 (document): its frames as
// parsed get their windows and loads, as if inserted now (Gecko's parser inserts each, and its
// BindToTree starts its load); 10 (element, html, origin, secure, isolated): the frame navigates to a
// document of another origin, in a new window of that origin, returned; 11 (window, top): its parent,
// or its top, as the current window sees it; 12 (window): the window as the current window sees it;
// 13 (window, index): its frame `index` as the current window sees it, or undefined; 14 (html, origin,
// secure, isolated): a root window, a frame whose embedder is in another runtime, returned; 15
// (window): that window is closed, with its frames' windows (a root window whose frame took another
// document, GAPS B254); 16 (element, target): the frame's document runs in another runtime, whose window
// is `target` (bridge.js's cross-origin proxy), or no longer (null): the other windows' accesses
// through the frame's WindowProxy go to `target`; returns whether the frame has a WindowProxy; 17
// (domain): the current window's origin domain becomes `domain` (document.domain's setter); 18: that
// origin domain, or null; 19: a key of the current window's origin-domain, or null for an opaque origin;
// 21: an array of the current window's number (`creation`; 0 for the page's first window), then each of its
// frames' element and number.
// Ops 0, 2, 4, 7, 11 and 12 and window[i] give a window of another origin as the current window's
// cross-origin view of it (ViewOfWindow); op 1 gives null for its document.
static bool Global_mrtWindows(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  MrtJs* js = tJs;
  int32_t op = args.get(0).isInt32() ? args.get(0).toInt32() : -1;
  JSObject* current = JS::CurrentGlobalOrNull(cx);
  MrtJs::FrameWindow* self = FrameWindowOf(current);
  switch (op) {
    case 0:
    case 1: {
      uint32_t el = NodeOf(args.get(1));
      MrtJs::FrameWindow* w = el ? OpenWindowOfFrame(el) : nullptr;
      if (!w) {
        args.rval().setNull();
        return true;
      }
      if (op == 0) return ViewOfWindow(cx, *w->global, args.rval());
      // a cross-origin frame's document is null to its embedder (HTMLIFrameElement's contentDocument)
      if (current && !SameOriginGlobals(current, *w->global)) {
        args.rval().setNull();
        return true;
      }
      return Wrap(cx, w->doc, args.rval());
    }
    case 2:
    case 7: {
      JSObject* g = current;
      // (a root window, whose embedder is in another process, is its own parent and top here;
      // bridge.js answers them with the embedder's cross-origin view, and so does ViewOfWalkEnd for
      // the windows under it)
      bool stepped = false, root = false;
      for (MrtJs::FrameWindow* w = self;; w = FrameWindowOf(g)) {
        if (!w || (!w->Gone() && !w->frame)) {
          root = true;
          break;
        }
        if (w->Gone()) break;
        JSObject* parent = WindowGlobalForDoc(mrt_dom_node_document(js->host, w->frame));
        if (!parent) break;
        g = parent;
        stepped = true;
        if (op == 2) break;
      }
      if (root && (op == 7 || !stepped)) return ViewOfWalkEnd(cx, g, args.rval());
      return ViewOfWindow(cx, g, args.rval());
    }
    case 3: {
      if (!self || self->Gone() || !self->frame) {
        args.rval().setNull();
        return true;
      }
      // null when the embedder is of another origin (Window::GetFrameElement's subsumes check)
      JSObject* embedder = WindowGlobalForDoc(mrt_dom_node_document(js->host, self->frame));
      // (of the frames that end together, the one removed has left its element already)
      MrtJs::FrameWindow* around = embedder ? FrameWindowOf(embedder) : nullptr;
      if (!embedder || !SameOriginGlobals(current, embedder) || (self->ending && !(around && around->ending))) {
        args.rval().setNull();
        return true;
      }
      return Wrap(cx, self->frame, args.rval());
    }
    case 4: {
      uint32_t doc = self ? self->doc : 1;
      std::vector<MrtJs::FrameWindow*> frames = ChildWindows(doc);
      JS::RootedObject array(cx, JS::NewArrayObject(cx, frames.size()));
      if (!array) return false;
      for (size_t i = 0; i < frames.size(); i++) {
        JS::RootedValue v(cx);
        if (!ViewOfWindow(cx, *frames[i]->global, &v) || !JS_SetElement(cx, array, i, v)) return false;
      }
      args.rval().setObject(*array);
      return true;
    }
    case 5: {
      if (!args.get(1).isObject()) {
        args.rval().setBoolean(false);
        return true;
      }
      // a window of another origin comes through the engine's wrapper between compartments
      JSObject* target = UnwrapWindow(&args.get(1).toObject());
      MrtJs::FrameWindow* w = FrameWindowOf(target);
      args.rval().setBoolean(w && w->Gone());
      return true;
    }
    case 6: {
      // (element, html or bytes, type, url, sameOrigin, language): the frame's new document at `url`. From a
      // string (srcdoc, about:blank): parsed as the MIME type says (an XML one is an XML document).
      // From a response's bytes (a Uint8Array): decoded and made into the document its type makes
      // (mrt_dom::Dom::load_document, B282); `sameOrigin` when the response is same-origin with the
      // frame's parent document, whose encoding it then inherits as a fallback (TryParentCharset);
      // `language` is the response's Content-Language header
      uint32_t el = NodeOf(args.get(1));
      MrtJs::FrameWindow* w = el ? OpenWindowOfFrame(el) : nullptr;
      std::string html, type, url;
      std::vector<uint8_t> bytes;
      bool fromBytes = w && CopyUint8Array(args.get(2), bytes);
      if (!w || (!fromBytes && !ArgUTF8(cx, args.get(2), html)) || (args.get(3).isString() && !ArgUTF8(cx, args.get(3), type)) ||
          (args.get(4).isString() && !ArgUTF8(cx, args.get(4), url))) {
        args.rval().setNull();
        return true;
      }
      uint32_t doc =
          fromBytes ? mrt_dom_load_document(js->host, bytes.data(), bytes.size(), type.data(), type.size(), url.data(), url.size(),
                                            JS::ToBoolean(args.get(5)) ? mrt_dom_node_document(js->host, el) : 0)
                    : mrt_dom_parse_typed_document(js->host, html.data(), html.size(), type.data(), type.size(), url.data(),
                                                   url.size(), true, false);
      if (!SetLanguageFromHeader(cx, doc, args.get(6))) return false;
      uint32_t before = w->doc;
      StopParser(before);
      mrt_dom_window_document_changed(js->host, before, doc);
      // (window.document reads w->doc: Window_getDocument)
      w->doc = doc;
      JS::RootedObject global(cx, *w->global);
      CloseFramesOf(before);
      // (Gecko's new document has a new inner window, without the old one's timers, and whose scripts
      // nobody stopped. Here the window is kept: the old document's timers go first, or an endless loop
      // among them would start again)
      CallWindowHook(cx, global, "dropPageTimers", JS::HandleValueArray::empty());
      if (ScriptsBlocked(global)) {
        std::erase_if(js->blockedGlobals, [&global](auto& g) { return g->get() == global; });
      }
      JS::RootedValue docValue(cx);
      {
        JSAutoRealm ar(cx, global);
        if (!Wrap(cx, doc, &docValue)) return false;
      }
      args.rval().set(docValue);
      return JS_WrapValue(cx, args.rval());
    }
    case 8: {
      // (document, parsed): the document takes the compatibility mode of what was written
      uint32_t doc = NodeOf(args.get(1)), parsed = NodeOf(args.get(2));
      if (doc && parsed) mrt_dom_set_document_mode(js->host, doc, mrt_dom_document_mode(js->host, parsed));
      args.rval().setUndefined();
      return true;
    }
    case 9: {
      if (uint32_t doc = NodeOf(args.get(1))) FramesInserted(cx, doc);
      args.rval().setUndefined();
      return true;
    }
    case 10: {
      // (element, html or bytes, origin, secure, isolated, type, url, language): the frame navigates to a
      // document of another origin of this runtime's site, or to a data: URL's (an opaque origin, in
      // its creator's process as Firefox runs it), in a new window of that origin (Gecko makes a new
      // inner window for a cross-origin navigation; SPEC decision 19): returns the new window. From
      // a response's bytes (a Uint8Array) the document is the one its `type` makes, decoded, with no
      // parent encoding to inherit (B282)
      uint32_t el = NodeOf(args.get(1));
      MrtJs::FrameWindow* w = el ? OpenWindowOfFrame(el) : nullptr;
      std::string html, origin, type, url;
      std::vector<uint8_t> bytes;
      bool fromBytes = w && CopyUint8Array(args.get(2), bytes);
      if (!w || (!fromBytes && !ArgUTF8(cx, args.get(2), html)) || !ArgUTF8(cx, args.get(3), origin) ||
          (args.get(6).isString() && !ArgUTF8(cx, args.get(6), type)) || (args.get(7).isString() && !ArgUTF8(cx, args.get(7), url))) {
        args.rval().setNull();
        return true;
      }
      size_t index = size_t(w - js->windows.data());
      uint32_t doc = fromBytes ? mrt_dom_load_document(js->host, bytes.data(), bytes.size(), type.data(), type.size(), url.data(), url.size(), 0)
                               : mrt_dom_parse_frame_document(js->host, html.data(), html.size());
      if (!SetLanguageFromHeader(cx, doc, args.get(8))) return false;
      uint64_t creation = w->creation;
      JS::RootedObject global(cx, CreateWindowGlobal(cx, el, doc, origin, JS::ToBoolean(args.get(4)), JS::ToBoolean(args.get(5))));
      if (!global) return false;
      // (the frame keeps its place in its parent's frames: the same browsing context)
      if (MrtJs::FrameWindow* now = FrameWindowOf(global)) now->creation = creation;
      // the old window, the frame's initial about:blank, is gone
      CloseWindow(index);
      return SetGlobal(cx, global, args.rval());
    }
    case 11: {
      // (window, top): that window's parent, or its top, as the current window sees it (bridge.js's
      // cross-origin views answer parent and top so)
      if (!args.get(1).isObject()) {
        args.rval().setNull();
        return true;
      }
      JSObject* g = UnwrapWindow(&args.get(1).toObject());
      bool top = JS::ToBoolean(args.get(2)), stepped = false, root = false;
      for (MrtJs::FrameWindow* w = FrameWindowOf(g);; w = FrameWindowOf(g)) {
        if (!w || (!w->Gone() && !w->frame)) {
          root = true;
          break;
        }
        if (w->Gone()) break;
        JSObject* parent = WindowGlobalForDoc(mrt_dom_node_document(js->host, w->frame));
        if (!parent) break;
        g = parent;
        stepped = true;
        if (!top) break;
      }
      if (root && (top || !stepped)) return ViewOfWalkEnd(cx, g, args.rval());
      return ViewOfWindow(cx, g, args.rval());
    }
    case 12:
      // (window): that window as the current window sees it (a message's source)
      return ViewOfWindow(cx, args.get(1).isObject() ? UnwrapWindow(&args.get(1).toObject()) : nullptr, args.rval());
    case 13: {
      // (window, index): that window's frame `index` as the current window sees it, or undefined
      // (a cross-origin window's indexed properties, CrossOriginGetOwnPropertyHelper)
      JSObject* g = args.get(1).isObject() ? UnwrapWindow(&args.get(1).toObject()) : nullptr;
      MrtJs::FrameWindow* w = g ? FrameWindowOf(g) : nullptr;
      std::vector<MrtJs::FrameWindow*> frames = ChildWindows(w ? w->doc : 1);
      double index = args.get(2).isNumber() ? args.get(2).toNumber() : -1;
      if (!g || !(index >= 0) || index >= frames.size()) {
        args.rval().setUndefined();
        return true;
      }
      return ViewOfWindow(cx, *frames[size_t(index)]->global, args.rval());
    }
    case 14: {
      // (html or bytes, origin, secure, isolated, width, height, type, url, language): a root window, a frame
      // whose embedder is in another runtime, of this runtime's site (Firefox runs all the tab's frames
      // of a site in its process, SPEC decision 19): a document parsed from `html`, or loaded from a
      // response's bytes as its `type` makes it (B282), in a new window of `origin`, laid out at the
      // frame's size, returned
      std::string html, origin, type, url;
      std::vector<uint8_t> bytes;
      bool fromBytes = CopyUint8Array(args.get(1), bytes);
      if ((!fromBytes && !ArgUTF8(cx, args.get(1), html)) || !ArgUTF8(cx, args.get(2), origin) ||
          (args.get(7).isString() && !ArgUTF8(cx, args.get(7), type)) || (args.get(8).isString() && !ArgUTF8(cx, args.get(8), url))) {
        args.rval().setNull();
        return true;
      }
      uint32_t doc = fromBytes ? mrt_dom_load_document(js->host, bytes.data(), bytes.size(), type.data(), type.size(), url.data(), url.size(), 0)
                               : mrt_dom_parse_frame_document(js->host, html.data(), html.size());
      if (!SetLanguageFromHeader(cx, doc, args.get(9))) return false;
      int32_t width = args.get(5).isNumber() ? int32_t(args.get(5).toNumber()) : 300;
      int32_t height = args.get(6).isNumber() ? int32_t(args.get(6).toNumber()) : 150;
      JS::RootedObject global(cx, CreateWindowGlobal(cx, 0, doc, origin, JS::ToBoolean(args.get(3)), JS::ToBoolean(args.get(4)), width, height));
      if (!global) return false;
      return SetGlobal(cx, global, args.rval());
    }
    case 15: {
      // (window): close it as a removed frame's window is closed (CloseWindow): its timers, observers
      // and frames end, and its windowClosed hook ends the cross-origin frames it opened
      JSObject* g = args.get(1).isObject() ? UnwrapWindow(&args.get(1).toObject()) : nullptr;
      MrtJs::FrameWindow* w = g ? FrameWindowOf(g) : nullptr;
      // The runtime's main window, a frame runtime's first frame whose element took another document
      // while the runtime still runs root windows of its site (GAPS B257): it gets an entry as a root
      // window has (doc 1, no frame), so that op 5 and the closed checks see it closed
      if (!w && g && g == *js->global) {
        js->windows.push_back({1, 0, std::make_unique<JS::PersistentRootedObject>(cx, g), false, ++js->windowsCreated});
        w = &js->windows.back();
      }
      if (w) CloseWindow(size_t(w - js->windows.data()));
      args.rval().setUndefined();
      return true;
    }
  }
  if (op == 21) {
    // (the number stays the frame's while its document changes, and a checkpoint keeps it)
    std::vector<MrtJs::FrameWindow*> frames = ChildWindows(self ? self->doc : 1);
    JS::RootedObject array(cx, JS::NewArrayObject(cx, 1 + frames.size() * 2));
    if (!array || !JS_SetElement(cx, array, 0, self ? double(self->creation) : 0.0)) return false;
    for (size_t i = 0; i < frames.size(); i++) {
      double creation = double(frames[i]->creation);
      JS::RootedValue el(cx);
      if (!Wrap(cx, frames[i]->frame, &el) || !JS_SetElement(cx, array, 1 + i * 2, el) ||
          !JS_SetElement(cx, array, 2 + i * 2, creation)) return false;
    }
    args.rval().setObject(*array);
    return true;
  }
  if (op == 20) {
    // the current window's frame element whatever its embedder's origin, or null: op 3 for the
    // runtime's own code (bridge.js's ownFrame), never for a page
    args.rval().setNull();
    if (!self || self->Gone() || !self->frame || self->ending || !WindowGlobalForDoc(mrt_dom_node_document(js->host, self->frame))) return true;
    return Wrap(cx, self->frame, args.rval());
  }
  if (op == 19) {
    // the current window's origin-domain as a key: windows with one key are of the same origin-domain
    // (EqualsConsideringDomain), so bridge.js shares their views of other windows (B376); null for
    // an opaque origin, which is only itself
    MrtPrincipals* principal = current ? PrincipalOf(current) : nullptr;
    if (!principal || principal->origin == "null") {
      args.rval().setNull();
      return true;
    }
    std::string key = principal->domain.empty()
        ? "o " + principal->origin
        : "d " + principal->origin.substr(0, principal->origin.find(':')) + " " + principal->domain;
    return NewString(cx, key.data(), key.size(), args.rval());
  }
  if (op == 17 || op == 18) {
    // 17 (domain): document.domain's setter, checked by bridge.js, sets the current window's origin
    // domain; 18: the origin domain, or null while it is null
    MrtPrincipals* principal = current ? PrincipalOf(current) : nullptr;
    if (op == 17) {
      JS::RootedString str(cx, JS::ToString(cx, args.get(1)));
      if (!str) return false;
      JS::UniqueChars utf8 = JS_EncodeStringToUTF8(cx, str);
      if (!utf8) return false;
      if (principal) principal->domain = utf8.get();
      args.rval().setUndefined();
      return true;
    }
    if (!principal || principal->domain.empty()) {
      args.rval().setNull();
      return true;
    }
    return NewString(cx, principal->domain.data(), principal->domain.size(), args.rval());
  }
  if (op == 16) {
    uint32_t el = NodeOf(args.get(1));
    MrtJs::FrameWindow* w = el ? OpenWindowOfFrame(el) : nullptr;
    JS::RootedObject proxy(cx, w ? js::ToWindowProxyIfWindow(*w->global) : nullptr);
    if (!proxy || proxy == *w->global) {
      args.rval().setBoolean(false);
      return true;
    }
    JS::RootedValue target(cx, args.get(2).isObject() ? args.get(2) : JS::UndefinedValue());
    {
      JSAutoRealm ar(cx, proxy);
      if (!JS_WrapValue(cx, &target)) return false;
    }
    js::SetProxyReservedSlot(proxy, 0, target);
    args.rval().setBoolean(true);
    return true;
  }
  JS_ReportErrorASCII(cx, "__mrtWindows: unknown op");
  return false;
}

// window.postMessage(message, options), as Gecko's Window::PostMessageMoz, a native: the message's
// source and origin are those of the window whose script called it (the incumbent global,
// JS::GetScriptedCallerGlobal), which a JS function cannot know. The window it was called on (this
// native's realm) gets the caller in its __mrt.postMessageFrom (bridge.js), and whether that caller
// is the runtime's own code (prelude.js, bridge.js): a listener the JS layer's dispatch calls, which
// Gecko calls from C++, so its incumbent is the one the listener keeps (bridge.js takes it then).
static bool Global_mrtPostMessage(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject target(cx, JS::CurrentGlobalOrNull(cx));
  JSObject* callerGlobal = JS::GetScriptedCallerGlobal(cx);
  bool runtimeCaller = CalledByRuntimeScript(cx);
  JS::RootedValue caller(cx, JS::ObjectValue(*js::ToWindowProxyIfWindow(callerGlobal ? callerGlobal : target.get())));
  JS::RootedValue mrt(cx), fn(cx);
  if (!JS_WrapValue(cx, &caller) || !JS_GetProperty(cx, target, "__mrt", &mrt) || !mrt.isObject()) return false;
  JS::RootedObject mrtObj(cx, &mrt.toObject());
  if (!JS_GetProperty(cx, mrtObj, "postMessageFrom", &fn)) return false;
  JS::RootedValueArray<5> callArgs(cx);
  callArgs[0].set(caller);
  callArgs[1].set(args.get(0));
  callArgs[2].set(args.get(1));
  callArgs[3].set(args.get(2));
  callArgs[4].setBoolean(runtimeCaller);
  return JS_CallFunctionValue(cx, mrtObj, fn, callArgs, args.rval());
}

// __mrtWithIncumbent(impl, name, length): a native function that calls impl with the same `this` and
// with the window whose script called it (the incumbent global, JS::GetScriptedCallerGlobal; undefined
// when no script is running) in front of its arguments. addEventListener keeps it with the listener,
// as Gecko's CallbackObject keeps its incumbent global, for window.event (WindowFromListener).
static bool WithIncumbent_Call(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedValue impl(cx, js::GetFunctionNativeReserved(&args.callee(), 0));
  JSObject* callerGlobal = JS::GetScriptedCallerGlobal(cx);
  JS::RootedValueVector callArgs(cx);
  if (!callArgs.append(callerGlobal ? JS::ObjectValue(*js::ToWindowProxyIfWindow(callerGlobal)) : JS::UndefinedValue())) return false;
  if (!JS_WrapValue(cx, callArgs[0])) return false;
  for (unsigned i = 0; i < args.length(); i++) {
    if (!callArgs.append(args[i])) return false;
  }
  return JS::Call(cx, args.thisv(), impl, JS::HandleValueArray(callArgs), args.rval());
}
// __mrtReportException(where, exn, what): `exn`, which a callback of the page's threw and the JS
// layer caught (a listener's, a timer's, an observer's, a script element's), reported at the window
// of `where`'s realm (the callback, the listener object, or a window), led by `what` on the console
// (ReportExceptionAt). The place of a thrown value that is not an Error is lost here (the JS catch
// has no exception stack).
static bool Global_mrtReportException(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject where(cx, args.get(0).isObject() ? &args[0].toObject() : nullptr);
  std::string what;
  if (!ArgUTF8(cx, args.get(2), what)) return false;
  JS::RootedValue exn(cx, args.get(1));
  ReportExceptionAt(cx, where, exn, nullptr, what);
  args.rval().setUndefined();
  return true;
}

static bool Global_mrtWithIncumbent(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!args.get(0).isObject() || !JS::IsCallable(&args[0].toObject()) || !args.get(1).isString()) {
    JS_ReportErrorASCII(cx, "__mrtWithIncumbent: (function, name, length)");
    return false;
  }
  JS::RootedString nameString(cx, args[1].toString());
  JS::UniqueChars name = JS_EncodeStringToUTF8(cx, nameString);
  if (!name) return false;
  unsigned length = args.get(2).isInt32() ? unsigned(args[2].toInt32()) : 0;
  JSFunction* fn = js::NewFunctionWithReserved(cx, WithIncumbent_Call, length, 0, name.get());
  if (!fn) return false;
  js::SetFunctionNativeReserved(JS_GetFunctionObject(fn), 0, args[0]);
  args.rval().setObject(*JS_GetFunctionObject(fn));
  return true;
}

// ---- the receiver checks of the members written in JS (prelude.js's guardMember, GAPS B147) ----
//
// Each member bridge.js and prelude.js write gets a receiver check in front, one per member per
// window. As a JS closure each check held its own environment, a function for its error and an entry
// in a WeakSet; Google Docs runs 14 windows, and the closures came to about 10 MiB of its JS heap
// (task 90b2e). This is the check as one native function, as the C++ layer's own members are
// (MemberTrampoline). Its two reserved slots hold the member and a spec array that the members of
// one interface with the same check share:
//   [0] the interface's name, [1] has(o, iface), [2] flags: GUARD_PROMISE, GUARD_LENIENT, GUARD_ON_GLOBAL
//   and the required argument count from bit 8, [3] the window's global, [4] fail(kind, label, iface,
//   required, passed), which makes the error or the rejected promise in the window's realm.
// The member's label in the messages ("canPlayType", "get paused") is the guard's own name.
enum { GUARD_MEMBER, GUARD_SPEC };
enum { GUARD_PROMISE = 1, GUARD_LENIENT = 2, GUARD_ON_GLOBAL = 4 };
enum { GUARD_FAIL_RECEIVER, GUARD_FAIL_RECEIVER_PROMISE, GUARD_FAIL_ARGUMENTS };

static bool GuardTrampoline(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* callee = &args.callee();
  JS::RootedValue member(cx, js::GetFunctionNativeReserved(callee, GUARD_MEMBER));
  JS::RootedObject spec(cx, &js::GetFunctionNativeReserved(callee, GUARD_SPEC).toObject());
  JS::RootedValue iface(cx), has(cx), flagsValue(cx), fail(cx);
  if (!JS_GetElement(cx, spec, 0, &iface) || !JS_GetElement(cx, spec, 1, &has) || !JS_GetElement(cx, spec, 2, &flagsValue)) {
    return false;
  }
  int32_t flags = flagsValue.toInt32();
  int32_t required = flags >> 8;
  JS::RootedValue self(cx, args.thisv());
  if ((flags & GUARD_ON_GLOBAL) && self.isNullOrUndefined() && !JS_GetElement(cx, spec, 3, &self)) return false;
  // a failed check: fail(kind, label, ...) gives the TypeError, or the rejected promise to return
  auto failWith = [&](int kind, JS::MutableHandleValue out) {
    if (!JS_GetElement(cx, spec, 4, &fail)) return false;
    JS::RootedValueArray<5> failArgs(cx);
    failArgs[0].setInt32(kind);
    JSString* label = JS_GetMaybePartialFunctionId(JS_GetObjectFunction(callee));
    if (label) failArgs[1].setString(label);
    failArgs[2].set(iface);
    failArgs[3].setInt32(required);
    failArgs[4].setInt32(int32_t(args.length()));
    return JS::Call(cx, JS::UndefinedHandleValue, fail, failArgs, out);
  };
  JS::RootedValueArray<2> hasArgs(cx);
  hasArgs[0].set(self);
  hasArgs[1].set(iface);
  JS::RootedValue implemented(cx);
  if (!JS::Call(cx, JS::UndefinedHandleValue, has, hasArgs, &implemented)) return false;
  if (!JS::ToBoolean(implemented)) {
    if (flags & GUARD_LENIENT) {
      args.rval().setUndefined();
      return true;
    }
    if (flags & GUARD_PROMISE) return failWith(GUARD_FAIL_RECEIVER_PROMISE, args.rval());
    JS::RootedValue error(cx);
    if (!failWith(GUARD_FAIL_RECEIVER, &error)) return false;
    JS_SetPendingException(cx, error);
    return false;
  }
  if (args.length() < unsigned(required)) {
    JS::RootedValue error(cx);
    if (!failWith(GUARD_FAIL_ARGUMENTS, &error)) return false;
    JS_SetPendingException(cx, error);
    return false;
  }
  return JS::Call(cx, self, member, JS::HandleValueArray::fromMarkedLocation(args.length(), args.array()), args.rval());
}

// The length of member `member` for its guard, read without defining the property (task 3a5e8).
//
// Reading `f.length` in JS resolves it on a function whose length the engine has not stored (a
// lazy one, or wherever the read site's inline cache does not answer): the resolve hook defines an
// own `length`, and the function then carries a slot buffer (64 bytes) for it. The guard pass reads
// some 1,500 members per window, so which windows paid depended on the engine's IC state: after
// stage 5a's native lists a frame's pass resolved 1,336 of them (about 80 KB a frame). An own
// `length` the glue defined is read as it is (JS_AlreadyHasOwnPropertyById runs no resolve hook);
// otherwise the function's own, as the resolve hook would have computed it.
static bool MemberLength(JSContext* cx, JS::HandleObject member, unsigned* length) {
  *length = 0;
  JS::RootedValue v(cx);
  JS::RootedId id(cx, JS::PropertyKey::NonIntAtom(JS_AtomizeAndPinString(cx, "length")));
  bool own = false;
  if (!JS_AlreadyHasOwnPropertyById(cx, member, id, &own)) return false;
  if (own || !JS_ObjectIsFunction(member)) {
    if (!JS_GetPropertyById(cx, member, id, &v)) return false;
    if (v.isInt32() && v.toInt32() > 0) *length = unsigned(v.toInt32());
    return true;
  }
  JSAutoRealm ar(cx, member);
  JS::RootedFunction fun(cx, JS_GetObjectFunction(member));
  uint16_t n = 0;
  if (!JS_GetFunctionLength(cx, fun, &n)) return false;
  *length = n;
  return true;
}

// __mrtGuard(member, spec, name, length): member `member` behind the receiver check above, a native
// function named `name` of length `length` (undefined: the member's own, MemberLength)
static bool Global_mrtGuard(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!args.get(0).isObject() || !JS::IsCallable(&args[0].toObject()) || !args.get(1).isObject() || !args.get(2).isString()) {
    JS_ReportErrorASCII(cx, "__mrtGuard: (member, spec, name, length)");
    return false;
  }
  JS::RootedString nameString(cx, args[2].toString());
  JS::UniqueChars name = JS_EncodeStringToUTF8(cx, nameString);
  if (!name) return false;
  unsigned length = args.get(3).isInt32() && args[3].toInt32() > 0 ? unsigned(args[3].toInt32()) : 0;
  if (args.get(3).isUndefined()) {
    JS::RootedObject member(cx, &args[0].toObject());
    if (!MemberLength(cx, member, &length)) return false;
  }
  JSFunction* fn = js::NewFunctionWithReserved(cx, GuardTrampoline, length, 0, name.get());
  if (!fn) return false;
  JSObject* obj = JS_GetFunctionObject(fn);
  js::SetFunctionNativeReserved(obj, GUARD_MEMBER, args[0]);
  js::SetFunctionNativeReserved(obj, GUARD_SPEC, args[1]);
  args.rval().setObject(*obj);
  return true;
}

// __mrtIsGuard(f): whether `f` is a guard __mrtGuard made
static bool Global_mrtIsGuard(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setBoolean(args.get(0).isObject() && JS_IsNativeFunction(&args[0].toObject(), GuardTrampoline));
  return true;
}

// __mrtIsNativeFunction(f): whether `f` is a function the C++ layer or the engine implements (not a
// script, nor a receiver guard): prelude.js's test for the members its receiver checks and names
// leave alone. Reads the function's flags only, so a lazy script is not compiled.
static bool Global_mrtIsNativeFunction(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  bool native = false;
  if (args.get(0).isObject()) {
    JSObject* obj = &args[0].toObject();
    if (JS::GetClass(obj)->isJSFunction()) {
      auto* fun = reinterpret_cast<JS::shadow::Function*>(obj);
      native = !(fun->flagsAndArgCount() & js::JS_FUNCTION_INTERPRETED_BITS) && !JS_IsNativeFunction(obj, GuardTrampoline);
    }
  }
  args.rval().setBoolean(native);
  return true;
}

// What implements a function the bindings expose, for the native-binding migration ledger (A27
// stage 1, task acbdb; bench/native-bindings/). Only with MRT_BINDINGS_PROBE=1: never in a normal run.
//
// __mrtBindingProbe(f) gives "trampoline" (a C++ member made by MemberTrampoline), "guard:<inner>"
// (a receiver guard __mrtGuard made, with the kind of the member it wraps), "bound:<target>",
// "native" (any other C++ or engine native), "script:<file>:<line>" (a JS function and where its
// source starts; this compiles a lazy function, so the probe run's memory is not a measurement), or
// "" for what is not a function.
static std::string BindingProbeKind(JSContext* cx, JS::HandleValue v, int depth) {
  if (!v.isObject() || depth > 4) return "";
  JS::RootedObject obj(cx, &v.toObject());
  if (JS_ObjectIsBoundFunction(obj)) {
    JS::RootedValue target(cx, JS::ObjectOrNullValue(JS_GetBoundFunctionTarget(obj)));
    return "bound:" + BindingProbeKind(cx, target, depth + 1);
  }
  if (!JS_ObjectIsFunction(obj)) return "";
  if (JS_IsNativeFunction(obj, MemberTrampoline)) return "trampoline";
  if (JS_IsNativeFunction(obj, GuardTrampoline)) {
    JS::RootedValue member(cx, js::GetFunctionNativeReserved(obj, GUARD_MEMBER));
    return "guard:" + BindingProbeKind(cx, member, depth + 1);
  }
  JS::RootedFunction fun(cx, JS_GetObjectFunction(obj));
  JSScript* script = JS_GetFunctionScript(cx, fun);
  if (!script) return "native";
  const char* file = JS_GetScriptFilename(script);
  return std::string("script:") + (file ? file : "?") + ":" + std::to_string(JS_GetScriptBaseLineNumber(cx, script));
}

static bool Global_mrtBindingProbe(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  std::string kind = BindingProbeKind(cx, args.get(0), 0);
  JSString* str = JS_NewStringCopyN(cx, kind.data(), kind.size());
  if (!str) return false;
  args.rval().setString(str);
  return true;
}

static bool DefineBindingProbe(JSContext* cx, JS::HandleObject global) {
  static const bool on = getenv("MRT_BINDINGS_PROBE") != nullptr;
  return !on || JS_DefineFunction(cx, global, "__mrtBindingProbe", Global_mrtBindingProbe, 1, 0);
}

// __mrtSetLegacyHook(fn): bridge.js's hook for this window's legacy platform object reflectors
// (LegacyReflectorHandler): fn(op, element, key, value)
static bool Global_mrtSetLegacyHook(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  if (!args.get(0).isObject() || !JS::IsCallable(&args[0].toObject()) || JS::GetClass(global) != &kGlobalClass) {
    JS_ReportErrorASCII(cx, "__mrtSetLegacyHook: (function), on a window");
    return false;
  }
  JS_SetReservedSlot(global, SLOT_LEGACY_HOOK, args[0]);
  args.rval().setUndefined();
  return true;
}

// ---- the pattern attribute's regular expressions (pattern.rs) ----

static bool RegExpInterrupt(JSContext*) { return false; }

void* mrt_regexp_context_new(void) {
  // (mrt_js_new initialized the engine: only a page's DOM asks)
  if (!sEngineStarted.load()) return nullptr;
  JSContext* cx = JS_NewContext(8 * 1024 * 1024);
  if (!cx) return nullptr;
  static const JSClass sGlobalClass = {"MrtPatternGlobal", JSCLASS_GLOBAL_FLAGS, &JS::DefaultGlobalClassOps};
  JS_SetNativeStackQuota(cx, 1024 * 1024);
  JS_AddInterruptCallback(cx, RegExpInterrupt);
  JSObject* global = nullptr;
  if (JS::InitSelfHostedCode(cx)) {
    JS::RealmOptions options;
    global = JS_NewGlobalObject(cx, &sGlobalClass, nullptr, JS::FireOnNewGlobalHook, options);
  }
  if (!global) {
    JS_DestroyContext(cx);
    return nullptr;
  }
  // (the realm stays entered, which keeps its global alive)
  JS::EnterRealm(cx, global);
  return cx;
}

void mrt_regexp_context_free(void* context) {
  JSContext* cx = static_cast<JSContext*>(context);
  JS::LeaveRealm(cx, nullptr);
  JS_DestroyContext(cx);
}

void mrt_regexp_interrupt(void* context) { JS_RequestInterruptCallback(static_cast<JSContext*>(context)); }

// nsContentUtils::IsPatternMatching
int32_t mrt_regexp_matches(void* context, const char16_t* pattern, size_t pattern_len, const char16_t* value, size_t value_len) {
  JSContext* cx = static_cast<JSContext*>(context);
  const JS::RegExpFlags flags(JS::RegExpFlag::UnicodeSets);
  // the pattern alone first: "a)(b" would be valid in the group below
  JS::RootedValue error(cx), result(cx, JS::NullValue());
  if (!JS::CheckRegExpSyntax(cx, pattern, pattern_len, flags, &error)) {
    JS_ClearPendingException(cx);
    return -1;
  }
  if (!error.isUndefined()) return 1;
  std::u16string whole = u"^(?:" + std::u16string(pattern, pattern_len) + u")$";
  JS::RootedObject expression(cx, JS::NewUCRegExpObject(cx, whole.data(), whole.size(), flags));
  size_t index = 0;
  if (!expression || !JS::ExecuteRegExpNoStatics(cx, expression, value, value_len, &index, true, &result)) {
    JS_ClearPendingException(cx);
    return -1;
  }
  return result.isNull() ? 0 : 1;
}

void mrt_js_shutdown(void) {
  if (sEngineStarted.load()) JS_ShutDown();
}

static void ReportPending(MrtJs* js) {
  JSContext* cx = js->cx;
  JS::ExceptionStack stack(cx);
  if (!JS::StealPendingExceptionStack(cx, &stack)) {
    if (js->workerEnded) return;
    fprintf(stderr, "mrt-js: uncatchable exception\n");
    return;
  }
  JS::ErrorReportBuilder report(cx);
  if (report.init(cx, stack, JS::ErrorReportBuilder::WithSideEffects)) {
    JS::PrintError(stderr, report, false);
  } else {
    JS_ClearPendingException(cx);
  }
}

// One window's __mrtAfterMicrotasks (bridge.js), in that window's realm. Absent without a bridge.
static void AfterProcessMicrotasksIn(MrtJs* js, JS::HandleObject global) {
  JSContext* cx = js->cx;
  JSAutoRealm ar(cx, global);
  JS::RootedValue fn(cx);
  if (!JS_GetProperty(cx, global, "__mrtAfterMicrotasks", &fn) || !fn.isObject()) {
    JS_ClearPendingException(cx);
    return;
  }
  JS::RootedValue rval(cx);
  if (!JS_CallFunctionValue(cx, global, fn, JS::HandleValueArray::empty(), &rval)) {
    js->errors++;
    ReportPending(js);
  }
}

// CycleCollectedJSContext::AfterProcessMicrotasks: after each microtask checkpoint IndexedDB's
// transactions are cleaned up (CleanupIDBTransactions): bridge.js's __mrtAfterMicrotasks, which makes
// the transactions of this task inactive and commits the finished ones. Gecko keeps one list for the
// whole JS context; here each window's bridge.js keeps its own, so every open window's is run, the
// page's first. Only the page's was before task 80d08: a frame window's transactions (an <iframe>, or
// with FRAMES_IN_PAGE a cross-site frame's root window) never went inactive or committed, so an
// upgrade in Facebook's fbsbx.com frame held its database, and every later transaction waited.
static void AfterProcessMicrotasks(MrtJs* js) {
  JSContext* cx = js->cx;
  JS::RootedObject global(cx, *js->global);
  AfterProcessMicrotasksIn(js, global);
  // by index: a call may open windows (the vector grows)
  for (size_t i = 0; i < js->windows.size(); i++) {
    if (js->windows[i].closed) continue;
    JS::RootedObject w(cx, *js->windows[i].global);
    if (w == global) continue;
    AfterProcessMicrotasksIn(js, w);
  }
  RunMicrotasks(cx);
}

// A microtask checkpoint (CycleCollectedJSContext::PerformMicroTaskCheckPoint): the promise jobs,
// then AfterProcessMicrotasks. At the end of each task (mrt_js_eval) and when a page callback the
// runtime called returns with no other page code on the stack (__mrtLeaveCallback). Does nothing
// while a checkpoint is running.
static void MicrotaskCheckpoint(MrtJs* js) {
  if (js->performingCheckpoint) return;
  JSContext* cx = js->cx;
  // the page's realm for AfterProcessMicrotasks: a listener in a frame's window of another origin
  // calls this from that window's compartment
  JSAutoRealm ar(cx, *js->global);
  js->performingCheckpoint = true;
  RunMicrotasks(cx);
  if (JS_IsExceptionPending(cx)) {
    js->errors++;
    ReportPending(js);
  }
  AfterProcessMicrotasks(js);
  js->performingCheckpoint = false;
}

// Ends the worker whose script was stopped in the task that ran, as if it had called close(): its
// thread ends with this task (worker.rs), and the page goes on without it.
static void CloseStoppedWorker(MrtJs* js) {
  if (!js->workerStopped || js->workerEnded) return;
  JS::RootedObject global(js->cx, *js->global);
  CallWindowHook(js->cx, global, "closeWorker", JS::HandleValueArray::empty());
}

// A source Rust evaluates is page code (a script, a test's) unless it is the runtime's own call
// into the glue: then the page code the glue calls counts itself.
static bool IsPageSource(const char* filename) {
  return strcmp(filename, "driver") != 0 && strcmp(filename, "worker") != 0;
}

// ---- the document's parser (mrt-dom's DocumentParser, driven by Page::parse_step) ----
//
// The page's document is parsed at its scripts' pace: the parser stops after each popped <script>,
// which runs before it goes on. Its changes to the tree are notified as Gecko's tree operations do
// (nsHtml5TreeOperation::Append: ContentAppended per node, to the mutation observers); the reactions
// that run script wait for the parser's next stop here: custom element connected reactions and
// upgrades (Gecko runs them after each operation that queued one), the windows of the frames
// inserted (BindToTree), and each <link>'s or <?xml-stylesheet?> PI's sheet load (bridge.js's
// parsedLink). Defined custom elements are upgraded at the stop, not constructed by the parser as
// Gecko's are.

extern "C" void mrt_js_parser_inserted(uint32_t aParent, uint32_t aChild) {
  if (!tJs || !aParent) return;
  NotifyChildAdded(aParent, aChild, !NextSibling(aChild));
  tJs->parserInserted.push_back(aChild);
  if (mrt_dom_ce_state(tJs->host, aChild) == CE_UNDEFINED && mrt_dom_node_document(tJs->host, aChild) == 1) {
    tJs->ce.mParserElements.emplace(aChild, uint32_t(tJs->ce.mParserElements.size()));
  }
}

// The parser's declarative shadow root on element `aElement`, named `aName` (HTML namespace): 1 when
// the custom element definition of that name in its document's registry has disabledFeatures:
// ["shadow"], so the root is refused as attachShadow would refuse it (Gecko's
// AttachDeclarativeShadowRoot calls Element::AttachShadow; CanAttachShadowDOM step 3).
extern "C" int32_t mrt_js_shadow_disabled(uint32_t aElement, const char* aName, size_t aLen) {
  if (!tJs) return 0;
  CustomElementDefinition* definition =
      LookupCustomElementDefinition(mrt_dom_node_document(tJs->host, aElement), std::string(aName, aLen));
  return definition && definition->mDisableShadow ? 1 : 0;
}

extern "C" void mrt_js_parser_will_remove(uint32_t aParent, uint32_t aChild) {
  if (!tJs || !aParent) return;
  NotifyContentWillBeRemoved(aParent, aChild);
}

// A parser stopped (at a script, the end of what was written, or the end): the reactions to what it
// inserted since its last stop, for each node not under another one inserted meanwhile, in the order
// they were inserted; each <link>'s load goes to `global`'s bridge.js (the window of the parser's
// document; none without one). With `checkpoint`, then a microtask checkpoint (the end tag's: only
// when no script is running, HTML's "if the JavaScript execution context stack is empty").
static void ParserStopped(MrtJs* js, JS::HandleObject global, bool checkpoint) {
  JSContext* cx = js->cx;
  std::vector<uint32_t> nodes = std::move(js->parserInserted);
  js->parserInserted.clear();
  std::unordered_set<uint32_t> inserted(nodes.begin(), nodes.end());
  std::vector<uint32_t> roots;
  for (uint32_t n : nodes) {
    bool under = false;
    for (uint32_t p = ParentNode(n); p && !under; p = ParentNode(p)) under = inserted.count(p) != 0;
    // A script-created parser can be writing into a frame's document, whose
    // shadow-including root is not the runtime's initial document.
    if (!under && WindowDocumentOfTree(n)) roots.push_back(n);
  }
  // the page's controls get their state keys, and the states kept under them, before any script sees them
  // (a frame that document.write made is as one script inserted: its docshell is created dynamically)
  for (uint32_t n : nodes) {
    if (!checkpoint && IsFrameElement(n)) continue;
    if (mrt_dom_node_document(js->host, n) == 1 && AddStateKey(n, 1, js->ce.mPageNumbers) && js->ce.mRestoresStates) js->ce.mToRestore.push_back(n);
  }
  if (!js->ce.mToRestore.empty()) RestoreParsedControls(nodes.empty() ? 0 : nodes.back());
  {
    AutoCEReaction ceReaction(cx);
    for (uint32_t r : roots) {
      EnqueueConnectedReactions(r);
      UpdateCustomControlsMoved(r, ParentNode(r));
    }
  }
  for (uint32_t r : roots) FramesInserted(cx, r);
  JS::RootedValue el(cx);
  for (uint32_t r : roots) {
    if (!global) break;
    for (uint32_t n = r; n; n = NextInSubtree(n, r)) {
      const char* name;
      size_t len;
      // (an <?xml-stylesheet?> PI loads its sheet as a <link> does: bridge.js tells them apart)
      bool pi = mrt_dom_kind(js->host, n) == KIND_COMMENT && (mrt_dom_node_flags(js->host, n) & COMMENT_PI);
      if (!pi && (mrt_dom_kind(js->host, n) != KIND_ELEMENT || mrt_dom_name(js->host, n, &name, &len) != NS_HTML ||
                  std::string_view(name, len) != "link"))
        continue;
      if (!WindowDocumentOfTree(n)) continue;
      if (Wrap(cx, n, &el)) CallWindowHook(cx, global, "parsedLink", JS::HandleValueArray(el));
    }
  }
  if (!checkpoint) return;
  MicrotaskCheckpoint(js);
  FlushRejections(js);
}

// The page's load parser stopped (Page::parse_step).
extern "C" void mrt_js_parser_stopped() {
  MrtJs* js = tJs;
  if (!js) return;
  SlowScriptTask task(js);
  JS::RootedObject global(js->cx, *js->global);
  ParserStopped(js, global, true);
}


// The parser popped `aScript`: bridge.js's parserScript runs it (or keeps it for later), then a
// microtask checkpoint (the end tag's, and the script's own).
extern "C" void mrt_js_parser_script(uint32_t aScript) {
  MrtJs* js = tJs;
  if (!js) return;
  SlowScriptTask task(js);
  JSContext* cx = js->cx;
  JS::RootedObject global(cx, *js->global);
  JS::RootedValue el(cx);
  if (Wrap(cx, aScript, &el)) CallWindowHook(cx, global, "parserScript", JS::HandleValueArray(el));
  MicrotaskCheckpoint(js);
  FlushRejections(js);
}

// The script that the text a parser-blocking script wrote stopped the page's load parser at: it runs now
// that the writing script has returned (Gecko's pending parsing-blocking script), and so does the one
// it stops the parser at in turn. One that is still loading does not run: bridge.js then says that the
// parser waits for it (parserWaits). Returns how many it handled.
extern "C" int32_t mrt_js_parser_blocked_script() {
  MrtJs* js = tJs;
  int32_t handled = 0;
  if (!js) return handled;
  while (js->writeStates.count(1) && js->writeStates[1].blocked && mrt_dom_write_parser(js->host, 0, 1, "", 0, 0) == 1) {
    SlowScriptTask task(js);
    handled++;
    const uint32_t script = js->writeStates[1].blocked;
    JS::RootedObject global(js->cx, *js->global);
    CallWindowHook(js->cx, global, "runBlockedScript", JS::HandleValueArray::empty());
    // (a hook that failed must not stop the load here for good)
    if (js->writeStates.count(1) && js->writeStates[1].blocked == script) SetParserBlocked(1, 0);
    MicrotaskCheckpoint(js);
    FlushRejections(js);
  }
  return handled;
}

int mrt_js_eval(MrtJs* js, const char* src, size_t len, const char* filename) {
  SlowScriptTask task(js);
  const uint32_t depth = js->callbackDepth;
  JSContext* cx = js->cx;
  bool page = IsPageSource(filename);
  JS::CompileOptions options(cx);
  options.setFileAndLine(filename, 1);
  JS::SourceText<mozilla::Utf8Unit> text;
  if (!text.init(cx, src, len, JS::SourceOwnership::Borrowed)) {
    js->errors++;
    ReportPending(js);
    return 0;
  }
  JS::RootedValue rval(cx);
  if (page) js->callbackDepth++;
  bool ok = JS::Evaluate(cx, options, text, &rval);
  js->callbackDepth = depth;  // (a script ended uncatchably skipped its __mrtLeaveCallback)
  if (!ok) {
    js->errors++;
    ReportPending(js);
  }
  MicrotaskCheckpoint(js);
  FlushRejections(js);
  CloseStoppedWorker(js);
  return ok;
}

int mrt_js_eval_number(MrtJs* js, const char* src, size_t len, const char* filename, double* out) {
  SlowScriptTask task(js);
  const uint32_t depth = js->callbackDepth;
  JSContext* cx = js->cx;
  bool page = IsPageSource(filename);
  *out = JS::GenericNaN();
  JS::CompileOptions options(cx);
  options.setFileAndLine(filename, 1);
  JS::SourceText<mozilla::Utf8Unit> text;
  JS::RootedValue rval(cx);
  if (page) js->callbackDepth++;
  bool ok = text.init(cx, src, len, JS::SourceOwnership::Borrowed) && JS::Evaluate(cx, options, text, &rval);
  js->callbackDepth = depth;
  if (ok && rval.isNumber()) *out = rval.toNumber();
  if (!ok) {
    js->errors++;
    ReportPending(js);
  }
  MicrotaskCheckpoint(js);
  FlushRejections(js);
  CloseStoppedWorker(js);
  return ok;
}

// Run a driver script and return its value as UTF-8 text (empty if it threw): `*out_len` bytes at
// the result, which stays valid until the next call on this thread.
const char* mrt_js_eval_string(MrtJs* js, const char* src, size_t len, const char* filename, size_t* out_len) {
  SlowScriptTask task(js);
  static thread_local std::string result;
  JSContext* cx = js->cx;
  result.clear();
  JS::CompileOptions options(cx);
  options.setFileAndLine(filename, 1);
  JS::SourceText<mozilla::Utf8Unit> text;
  JS::RootedValue rval(cx);
  bool ok = text.init(cx, src, len, JS::SourceOwnership::Borrowed) && JS::Evaluate(cx, options, text, &rval) &&
            ArgUTF8(cx, rval, result);
  if (!ok) {
    js->errors++;
    ReportPending(js);
  }
  MicrotaskCheckpoint(js);
  FlushRejections(js);
  *out_len = result.size();
  return result.data();
}

size_t mrt_js_errors(MrtJs* js) { return js->errors; }

namespace {
struct FixtureCensus {
  struct NodeData {};
  std::map<std::string, size_t> counts;
  // The page's compartment. Objects of other compartments (the checkpoint writer's debugger realm;
  // the census refuses frames and workers) are counted under "other-compartment/<class>".
  JS::Compartment* page = nullptr;
  // (task 64af4) the compartments of the page's other windows (a window of another origin has one of
  // its own): their objects are the page's too, and a wrapper between two of them is counted as
  // "WindowCrossCompartmentWrapper", which the engine makes again when a reference crosses
  std::set<JS::Compartment*> windows;
  bool PageCompartment(JS::Compartment* c) const { return c == page || windows.count(c); }
  // (task 1db3e) the module scripts' namespaces, engine proxies of the class "Proxy" too, which the
  // checkpoint's module entries make again: counted as "ModuleNamespace"
  std::set<JSObject*> namespaces;

  bool operator()(JS::ubi::BreadthFirst<FixtureCensus>&, JS::ubi::Node,
                  const JS::ubi::Edge& edge, NodeData*, bool first) {
    if (first) {
      const char16_t* type = edge.referent.typeName();
      std::string key(type, type + std::char_traits<char16_t>::length(type));
      if (const char* clasp = edge.referent.jsObjectClassName()) {
        JSObject* obj = edge.referent.is<JSObject>() ? edge.referent.as<JSObject>() : nullptr;
        if (obj && page && !PageCompartment(JS::GetCompartment(obj))) key = "other-compartment";
        key += '/';
        // The WindowProxy's class and cross-compartment wrappers are named "Proxy", as a page's
        // scripted proxies are: name them apart, so the checkpoint registry can tell them apart.
        if (obj && js::IsWindowProxy(obj)) {
          key += "WindowProxy";
        } else if (obj && js::IsCrossCompartmentWrapper(obj)) {
          JSObject* target = js::UncheckedUnwrap(obj, /* stopAtWindowProxy = */ false);
          key += page && PageCompartment(JS::GetCompartment(obj)) && PageCompartment(JS::GetCompartment(target))
                     ? "WindowCrossCompartmentWrapper"
                     : "CrossCompartmentWrapper";
        } else if (obj && namespaces.count(obj)) {
          key += "ModuleNamespace";
        } else {
          key += clasp;
        }
      }
      ++counts[key];
    }
    return true;
  }
};
}  // namespace

// (task 5da5c) Why the page's frame windows refuse a checkpoint, or null when each is the window of
// a frame, with a baseline recorded when it was made. A window of another origin, in a compartment of
// its own, and a frame whose document runs in another runtime are saved since task 64af4; a closed
// window since task 355af. A root window (a frame of another runtime's page) is not yet.
static const char* CheckpointWindowsRefusal(MrtJs* js) {
  for (auto& w : js->windows) {
    // (a root window, a frame whose embedder runs in another runtime, is saved since task 64af4; the
    // runtime's own main window closed while it runs root windows, B257, is not)
    if (!w.frame && w.doc == 1) return "main-window-closed";
    // (a frame whose document runs in another runtime, its WindowProxy pointing at bridge.js's proxy
    // of that window, op 16, is saved with the driver's id since task 64af4)
    if (w.checkpointBaseline.empty()) return "frame-without-baseline";
  }
  return nullptr;
}

// (task 5da5c) The baseline script each new window runs on a page opted in to checkpoints.
void mrt_js_checkpoint_set_window_script(MrtJs* js, const char* src, size_t len) { js->checkpointWindowScript.assign(src, len); }

size_t mrt_js_checkpoint_window_count(MrtJs* js) { return js->windows.size(); }

// (task 5da5c) Run `src` through window `realm`'s __mrtDebuggerEval (0 the page's window, i + 1 frame
// window i): a debugger realm whose `target` is that window. Its result as UTF-8 text (empty if it
// failed), valid until the next call on this thread.
const char* mrt_js_checkpoint_window_eval(MrtJs* js, size_t realm, const char* src, size_t len, size_t* out_len) {
  static thread_local std::string result;
  result.clear();
  JSContext* cx = js->cx;
  if (realm <= js->windows.size()) {
    JS::RootedObject global(cx, realm ? *js->windows[realm - 1].global : *js->global);
    JSAutoRealm ar(cx, global);
    JS::RootedValue fn(cx), rval(cx);
    JS::RootedString text(cx, JS_NewStringCopyN(cx, src, len));
    JS::RootedValueArray<1> argv(cx);
    if (text) argv[0].setString(text);
    if (!text || !JS_GetProperty(cx, global, "__mrtDebuggerEval", &fn) || !JS::Call(cx, global, fn, argv, &rval) ||
        !ArgUTF8(cx, rval, result)) {
      JS_ClearPendingException(cx);
      result.clear();
    }
  }
  MicrotaskCheckpoint(js);
  *out_len = result.size();
  return result.data();
}

// (task 5da5c) Frame window `i` (realm i + 1 of a checkpoint), as the writer records it. The strings
// stay valid until the window list changes.
struct MrtCheckpointWindow {
  uint32_t doc, frame, initial_doc;
  // (proxy: the window has a WindowProxy of its own, as a frame's initial window has; task 64af4)
  int32_t closed, secure, isolated, proxy;
  uint64_t creation;
  const char* origin;
  size_t origin_len;
  const char* baseline;
  size_t baseline_len;
};
int mrt_js_checkpoint_window(MrtJs* js, size_t i, MrtCheckpointWindow* out) {
  if (i >= js->windows.size()) return 0;
  auto& w = js->windows[i];
  JS::Realm* realm = JS::GetObjectRealmOrNull(*w.global);
  auto* principal = static_cast<MrtPrincipals*>(JS::GetRealmPrincipals(realm));
  static thread_local std::string origin;
  origin = principal ? principal->origin : std::string("null");
  bool isolated = false;
  {
    JSContext* cx = js->cx;
    JS::RootedObject global(cx, *w.global);
    JSAutoRealm ar(cx, global);
    JS::RootedValue v(cx);
    // (as CreateFrameWindow reads its parent's)
    if (JS_GetProperty(cx, global, "crossOriginIsolated", &v)) isolated = JS::ToBoolean(v);
    JS_ClearPendingException(cx);
  }
  int proxy = js::ToWindowProxyIfWindow(*w.global) != *w.global ? 1 : 0;
  *out = {w.doc, w.frame, w.initialDoc, w.closed, JS::GetIsSecureContext(realm) ? 1 : 0, isolated ? 1 : 0, proxy, w.creation,
          origin.data(), origin.size(), w.checkpointBaseline.data(), w.checkpointBaseline.size()};
  return 1;
}

// (task 5da5c) Make frame `frame`'s window again on a restored page, as CreateFrameWindow made it: a
// global of `origin` with its WindowProxy, made with the document it was made with (`initial_doc`,
// in the restored arena), then given its current document `doc` as a same-origin navigation does
// (op 6), without the navigation's load. Since task 64af4 a window a navigation to another origin
// made (op 10) is made again without a WindowProxy (`proxy` 0), and every window gets its saved
// creation number (such a window took its frame's first one, keeping its place in the frames).
// Returns 0 when the arguments name no such nodes.
int mrt_js_checkpoint_open_window(MrtJs* js, uint32_t doc, uint32_t initial_doc, uint32_t frame, const char* origin, size_t origin_len,
                                  int secure, int isolated, int proxy, uint64_t creation, int32_t width, int32_t height) {
  JSContext* cx = js->cx;
  // (a root window, task 64af4: no frame element, laid out at `width` by `height`, as op 14 makes it)
  if (js->worker || !doc || !initial_doc || mrt_dom_kind(js->host, doc) != KIND_DOCUMENT ||
      mrt_dom_kind(js->host, initial_doc) != KIND_DOCUMENT ||
      (frame && (!IsFrameElement(frame) || OpenWindowOfFrame(frame) || !WindowGlobalForDoc(mrt_dom_node_document(js->host, frame)))) ||
      (!frame && (proxy || doc != initial_doc || width < 1 || height < 1 || width > 100000 || height > 100000))) {
    return 0;
  }
  for (auto& w : js->windows)
    if (w.doc == doc || w.doc == initial_doc) return 0;
  std::string o(origin, origin_len);
  if (!creation || creation > (uint64_t(1) << 40)) return 0;
  JS::RootedObject global(cx, CreateWindowGlobal(cx, frame, initial_doc, o, secure, isolated, frame ? 300 : width, frame ? 150 : height, proxy != 0));
  if (!global) {
    JS_ClearPendingException(cx);
    return 0;
  }
  MrtJs::FrameWindow* w = FrameWindowOf(global);
  if (!w) return 0;
  w->creation = creation;
  js->windowsCreated = std::max(js->windowsCreated, creation);
  if (doc != initial_doc) {
    mrt_dom_window_document_changed(js->host, w->doc, doc);
    w->doc = doc;
  }
  return 1;
}

// (task 355af) Close frame window `i` again on a restored page, as removing its frame did on the
// source (CloseWindow: its document's window closed, the frames in it closed, its windowClosed hook).
int mrt_js_checkpoint_close_window(MrtJs* js, size_t i) {
  if (js->worker || i >= js->windows.size() || js->windows[i].closed || !js->windows[i].frame) return 0;
  CloseWindow(i);
  return 1;
}

int mrt_js_checkpoint_fixture_census(MrtJs* js, const char** out) { return mrt_js_checkpoint_census(js, 0, out); }

// The census; with `timers`, pending timers do not refuse the page but are counted ("Timers\t<n>"):
// the checkpoint writer saves the page's and refuses the others (task e39c6).
int mrt_js_checkpoint_census(MrtJs* js, int timers, const char** out) {
  JSContext* cx = js->cx;
  auto reject = [out](const char* reason) {
    *out = reason;
    return 0;
  };
  if (js->callbackDepth || js->performingCheckpoint || !tListenerDispatches.empty() ||
      !js->writeStates.empty() || !js->parserInserted.empty()) {
    return reject("task-active");
  }
  if (JS::IsIncrementalGCInProgress(cx) || JS::IsGCScheduled(cx)) {
    return reject("gc-active-or-scheduled");
  }
  // (a worker's own global is saved by its thread since task 355af; the test frame globals are not)
  if (!js->frames.empty()) {
    return reject("multiple-realms-or-worker");
  }
  // Frame windows (task 5da5c): the windows of frames are saved, of any origin and of frames whose
  // documents run in other runtimes (task 64af4), and closed ones (task 355af); a root window is not
  // yet.
  if (const char* why = CheckpointWindowsRefusal(js)) return reject(why);
  if (js->errors || JS_IsExceptionPending(cx)) return reject("script-error");
  // Observers are saved (task e39c6) when nothing waits for delivery: no records, transient
  // receivers or scheduled run (the microtask checkpoint before a task boundary delivers them), and
  // no slotchange signal.
  if (js->mo.sScheduledMutationObservers || !js->signalSlots.empty()) return reject("observers");
  for (auto& o : js->mo.mObservers) {
    if (o->mWaitingForRun || !o->mPendingMutations.empty() || !o->mTransientReceivers.empty() || !o->mCurrentMutations.empty()) {
      return reject("observers");
    }
  }
  // Definitions are saved (task e39c6); reactions waiting, an upgrade or a definition under way are
  // not, nor another window's registry (frames are refused above).
  if (!js->ce.mReactionQueue.empty() || !js->ce.mReactionsStack.empty() || !js->ce.mBackupQueue.empty() ||
      js->ce.mRecursionDepth) {
    return reject("custom-element-reactions");
  }
  for (auto& [doc, registry] : js->ce.mRegistries) {
    if (registry->mIsCustomDefinitionRunning || (doc != 1 && !registry->mDefinitions.empty())) return reject("custom-element-reactions");
    for (auto& def : registry->mDefinitions) {
      if (!def->mConstructionStack.empty()) return reject("custom-element-reactions");
      // a definition's local name and the elements' is values are not in the image (B276)
      if (def->mLocalName != def->mType) return reject("customized-built-in-elements");
    }
  }
  if (!js->ce.mIsValue.empty()) return reject("customized-built-in-elements");

  uint32_t pending = 0;
  // The test owns the page scripts and invokes this after Page::eval has drained microtasks.
  // Read the prelude's queue without evaluating JavaScript or running its timer scheduler.
  {
    JSAutoRealm realm(cx, *js->global);
    JS::RootedValue value(cx);
    for (const char* name : {"__mrt", "shared", "timers"}) {
      JS::RootedObject holder(cx, value.isObject() ? &value.toObject() : js->global->get());
      if (!JS_GetProperty(cx, holder, name, &value) || !value.isObject()) {
        JS_ClearPendingException(cx);
        return reject("fixture-queue-unavailable");
      }
    }
    JS::RootedObject timerMap(cx, &value.toObject());
    js::ESClass clasp;
    if (!JS::GetBuiltinClass(cx, timerMap, &clasp) || clasp != js::ESClass::Map) {
      JS_ClearPendingException(cx);
      return reject("fixture-queue-unavailable");
    }
    pending = JS::MapSize(cx, timerMap);
    if (pending && !timers) return reject("pending-tasks");
  }

  // RootList evicts the nursery for observation. The census is diagnostic and does not account
  // for every off-heap buffer, weak entry or native pointer field that a checkpoint must handle.
  FixtureCensus census;
  census.page = JS::GetCompartment(*js->global);
  for (auto& w : js->windows) census.windows.insert(JS::GetCompartment(*w.global));
  // (a module's namespace, made once and kept in its record's reserved slot 2,
  // ModuleObject::NamespaceSlot; undefined until made)
  auto addNamespace = [&](ModuleScript* ms) {
    JSObject* record = ms ? ms->mModuleRecord.get() : nullptr;
    JS::Value ns = record ? JS::GetReservedSlot(record, 2) : JS::UndefinedValue();
    if (ns.isObject()) census.namespaces.insert(&ns.toObject());
  };
  for (auto& entry : js->modules.mFetchedModules) addNamespace(entry.second.get());
  for (auto& ms : js->modules.mInline) addNamespace(ms.get());
  {
    JS::ubi::RootList roots(cx);
    auto [ok, nogc] = roots.init();
    if (!ok) return reject("census-failed");
    JS::ubi::BreadthFirst<FixtureCensus> walk(cx, census, nogc);
    walk.wantNames = false;
    if (!walk.addStart(JS::ubi::Node(&roots)) || !walk.traverse()) {
      return reject("census-failed");
    }
  }
  static thread_local std::string report;
  report.clear();
  for (const auto& [name, count] : census.counts) {
    report += name + '\t' + std::to_string(count) + '\n';
  }
  if (pending) report += "Timers\t" + std::to_string(pending) + '\n';
  *out = report.c_str();
  return 1;
}

int mrt_js_checkpoint_fixture_addresses(MrtJs* js, uintptr_t out[4]) {
  JSContext* cx = js->cx;
  JSAutoRealm realm(cx, *js->global);
  JS::RootedValue value(cx);
  if (!JS_GetProperty(cx, *js->global, "checkpointRoot", &value) || !value.isObject()) return 0;
  JS::RootedObject graph(cx, &value.toObject());
  if (!JS_GetProperty(cx, graph, "update", &value) || !value.isObject()) return 0;
  JS::RootedObject closure(cx, &value.toObject());
  if (!JS_GetProperty(cx, graph, "buffer", &value) || !value.isObject()) return 0;
  JS::RootedObject buffer(cx, &value.toObject());
  if (!JS::IsArrayBufferObject(buffer)) return 0;

  JS::AutoCheckCannotGC nogc;
  bool shared = false;
  const uint8_t* storage = JS::GetArrayBufferData(buffer, &shared, nogc);
  if (!storage || shared) return 0;
  out[0] = reinterpret_cast<uintptr_t>(graph.get());
  out[1] = reinterpret_cast<uintptr_t>(closure.get());
  out[2] = reinterpret_cast<uintptr_t>(buffer.get());
  out[3] = reinterpret_cast<uintptr_t>(storage);
  return 1;
}

// A test aid for the DOM checkpoint fixture: the one listener list a preserved node reflector holds,
// with one click entry registered by the page window, no signal and no flags but capture, once and
// passive. Fills `record` and defines `checkpointListener` on the page global, the entry's callback;
// the caller deletes it. Returns 0 when no preserved reflector holds a list, or the one found is not
// of that form. (The checkpoint writer reads every list through nativeState.)
int mrt_js_checkpoint_listener(MrtJs* js, MrtCheckpointFixtureListener* record) {
  JSContext* cx = js->cx;
  if (js->worker || !js->windows.empty() || !js->frames.empty() || js->callbackDepth ||
      js->performingCheckpoint || !tListenerDispatches.empty()) {
    return 0;
  }
  JSAutoRealm realm(cx, *js->global);
  JS::RootedObject incumbent(cx, js::ToWindowProxyIfWindow(js->global->get()));
  JS::RootedObject listObj(cx), target(cx);
  JS::RootedValue value(cx);
  constexpr uint32_t flagsMask = LF_CAPTURE | LF_ONCE | LF_PASSIVE;
  {
    uint32_t node = 0;
    for (size_t i = 0; i < js->cache.size(); i++) {
      JSObject* reflector = js->preserved[i] ? js->cache[i].get() : nullptr;
      if (!reflector) continue;
      JS::RootedObject candidate(cx, reflector);
      JS::RootedObject found(cx);
      if (!ListObjectOf(cx, candidate, false, &found)) {
        JS_ClearPendingException(cx);
        return 0;
      }
      if (!found) continue;
      if (listObj) return 0;  // a second list: not one record
      listObj = found;
      target = candidate;
      node = uint32_t(i);
    }
    if (!listObj || mrt_dom_kind(js->host, node) != KIND_ELEMENT) return 0;
    const ListenerList* list = ListOf(listObj);
    if (list->entries.size() != 1) return 0;
    const ListenerEntry& entry = list->entries[0];
    if (!entry.type.get().isString() || !JS_LinearStringEqualsAscii(entry.type.get().toLinearString(), "click") ||
        !entry.callback.get().isObject() || entry.incumbent.get() != incumbent || entry.signal ||
        entry.follower || (entry.flags & ~flagsMask)) {
      return 0;
    }
    value = entry.callback.get();
    if (!JS_DefineProperty(cx, *js->global, "checkpointListener", value, JSPROP_ENUMERATE)) {
      JS_ClearPendingException(cx);
      return 0;
    }
    *record = {node, entry.flags, entry.id, list->nextId};
    return 1;
  }
}

// The node IDs whose cached reflector is preserved (strong: it carries expandos or native state),
// in ID order. Writes at most `cap` and returns the total, so a caller can retry with more room.
size_t mrt_js_checkpoint_preserved_nodes(MrtJs* js, uint32_t* out, size_t cap) {
  size_t n = 0;
  for (size_t i = 0; i < js->cache.size(); i++) {
    if (js->preserved[i] && js->cache[i].unbarrieredGet()) {
      if (n < cap) out[n] = uint32_t(i);
      n++;
    }
  }
  return n;
}

// Define `checkpointReflectors` on the page global: an [id, reflector] pair for each node whose
// reflector is cached and alive, so the checkpoint writer can name a reflector it reaches by node ID;
// and `checkpointAttrs`, the preserved attached Attrs and lists (roots, as preserved reflectors are;
// task 0f662 added the lists, declarations and maps the list table keeps). Makes no
// reflector. The writer deletes both before page code runs again.
int mrt_js_checkpoint_stage_reflectors(MrtJs* js) {
  JSContext* cx = js->cx;
  // (task 5da5c: the reflectors of every window's nodes; same-origin frames share the compartment)
  // (a worker's global since task 355af: its own runtime, saved by its thread)
  if (!js->frames.empty() || js->callbackDepth || CheckpointWindowsRefusal(js)) return 0;
  JSAutoRealm realm(cx, *js->global);
  JS::RootedObject pairs(cx, JS::NewArrayObject(cx, 0));
  if (!pairs) return 0;
  JS::RootedValue value(cx);
  uint32_t n = 0;
  for (size_t i = 0; i < js->cache.size(); i++) {
    JSObject* reflector = js->cache[i].get();
    if (!reflector) continue;
    JS::RootedValueArray<2> pair(cx);
    pair[0].setNumber(uint32_t(i));
    pair[1].setObject(*reflector);
    JS::RootedObject entry(cx, JS::NewArrayObject(cx, pair));
    value.setObjectOrNull(entry);
    if (!entry || !JS_SetElement(cx, pairs, n++, value)) {
      JS_ClearPendingException(cx);
      return 0;
    }
  }
  value.setObject(*pairs);
  if (!JS_DefineProperty(cx, *js->global, "checkpointReflectors", value, 0)) {
    JS_ClearPendingException(cx);
    return 0;
  }
  // the attached Attrs and the lists the page put state on: the list table holds them as the wrapper
  // cache holds a preserved reflector
  JS::RootedObject attrs(cx, JS::NewArrayObject(cx, 0));
  if (!attrs) return 0;
  n = 0;
  for (auto& [key, e] : js->lists) {
    JSObject* attr = e.preserved ? e.list.get() : nullptr;
    if (!attr || !(JS::GetClass(attr) == &kAttrClass || CheckpointListLike(JS::GetClass(attr)))) continue;
    value.setObject(*attr);
    if (!JS_SetElement(cx, attrs, n++, value)) {
      JS_ClearPendingException(cx);
      return 0;
    }
  }
  value.setObject(*attrs);
  if (!JS_DefineProperty(cx, *js->global, "checkpointAttrs", value, 0)) {
    JS_ClearPendingException(cx);
    return 0;
  }
  return 1;
}

// (task 0dc13) Parse the checkpoint loader's graph (`len` bytes of UTF-8 JSON, which the Rust
// loader has validated) in the page's realm and define it as `$mrtGraph` on the page global, for
// restore.js to take. ASCII text is parsed in place as Latin-1; other text through a JS string. No
// script source and no string literal of the text are made.
int mrt_js_checkpoint_parse_graph(MrtJs* js, const char* text, size_t len) {
  JSContext* cx = js->cx;
  JSAutoRealm realm(cx, *js->global);
  if (len > UINT32_MAX) return 0;
  bool ascii = true;
  for (size_t i = 0; i < len && ascii; i++) ascii = static_cast<unsigned char>(text[i]) < 0x80;
  JS::RootedValue value(cx);
  bool ok;
  if (ascii) {
    ok = JS_ParseJSON(cx, reinterpret_cast<const JS::Latin1Char*>(text), uint32_t(len), &value);
  } else {
    JS::RootedString str(cx, JS_NewStringCopyUTF8N(cx, JS::UTF8Chars(text, len)));
    ok = str && JS_ParseJSON(cx, str, &value);
  }
  if (!ok || !JS_DefineProperty(cx, *js->global, "$mrtGraph", value, JSPROP_ENUMERATE)) {
    JS_ClearPendingException(cx);
    return 0;
  }
  return 1;
}

// (task ecc1f) Whether this glue was built with the heap image experiment's engine.
int mrt_js_heap_image_supported(void) {
#ifdef MRT_HEAP_IMAGE
  return 1;
#else
  return 0;
#endif
}

// (task ecc1f) Restore a heap image's cells in the page's realm (JS::HeapImage::Read: every check on
// the bytes, then raw tenured cells with their values) and stage them for restore.js as the page
// global's `checkpointHeapCells`, in cell order. Returns the cell count; -1 when the engine refused
// the image (its reason on stderr), -2 without the experiment's engine. `stats` (11 numbers): cells,
// buffers, templates, check, shapes and install milliseconds, then install's two passes in
// milliseconds (alloc, write) and the relocated object words (task 363f4), then the string values
// made and the milliseconds that took (task 520ac). (task 72925) `contiguous` places the cells in one
// mapped range registered with the GC, else each comes from the zone's free lists; then 4 more
// numbers: 1 if the range was used, its registration milliseconds (part of alloc), chunks and arenas.
// (task e8572) Then the range's start address (0 on the free lists), so that restores in fresh
// processes can be shown to have relocated the cells to different bases.
int64_t mrt_js_heap_image_read(MrtJs* js, const uint8_t* data, size_t len, int contiguous, double* stats) {
#ifdef MRT_HEAP_IMAGE
  JSContext* cx = js->cx;
  JSAutoRealm realm(cx, *js->global);
  JS::RootedVector<JSObject*> cells(cx);
  JS::HeapImage::ReadStats s;
  JS::HeapImage::ReadOptions options;
  options.contiguous = contiguous != 0;
  if (!JS::HeapImage::Read(cx, data, len, &cells, &s, options)) {
    JS::ExceptionStack exnStack(cx);
    if (JS::StealPendingExceptionStack(cx, &exnStack)) {
      JS::ErrorReportBuilder builder(cx);
      if (builder.init(cx, exnStack, JS::ErrorReportBuilder::NoSideEffects) && builder.toStringResult()) {
        fprintf(stderr, "checkpoint: %s\n", builder.toStringResult().c_str());
      }
    }
    JS_ClearPendingException(cx);
    return -1;
  }
  JS::RootedValueVector values(cx);
  for (JSObject* cell : cells) {
    if (!values.append(JS::ObjectValue(*cell))) {
      JS_ClearPendingException(cx);
      return -1;
    }
  }
  JS::RootedObject array(cx, JS::NewArrayObject(cx, values));
  if (!array || !JS_DefineProperty(cx, *js->global, "checkpointHeapCells", array, 0)) {
    JS_ClearPendingException(cx);
    return -1;
  }
  stats[0] = s.cells;
  stats[1] = s.buffers;
  stats[2] = s.templates;
  stats[3] = s.checkMs;
  stats[4] = s.shapesMs;
  stats[5] = s.installMs;
  stats[6] = s.allocMs;
  stats[7] = s.writeMs;
  stats[8] = double(s.relocations);
  stats[9] = s.strings;
  stats[10] = s.stringsMs;
  stats[11] = s.contiguous ? 1 : 0;
  stats[12] = s.registerMs;
  stats[13] = s.chunks;
  stats[14] = s.arenas;
  stats[15] = double(s.rangeStart);
  return int64_t(cells.length());
#else
  return -2;
#endif
}

// Define `checkpointNatives` on the page global: the checkpoint loader's makers of native objects
// (native_checkpoint.h). Only the loader's program runs while it is defined; it deletes it first.
int mrt_js_checkpoint_stage_natives(MrtJs* js) {
  JSContext* cx = js->cx;
  // (a worker's global since task 355af: its own runtime, saved by its thread)
  if (!js->frames.empty() || js->callbackDepth || CheckpointWindowsRefusal(js)) return 0;
  // (task 5da5c) on each window, made in its realm: a maker makes its objects in the realm of the
  // window whose natives are called
  std::vector<JSObject*> globals{*js->global};
  for (auto& w : js->windows) globals.push_back(*w.global);
  JS::RootedObject global(cx);
  for (size_t i = 0; i < globals.size(); i++) {
    global = i ? *js->windows[i - 1].global : *js->global;
    JSAutoRealm realm(cx, global);
    JS::RootedObject natives(cx, JS_NewPlainObject(cx));
    JS::RootedValue value(cx);
    if (natives) value.setObject(*natives);
    if (!natives || !JS_DefineFunctions(cx, natives, kCheckpointNatives) ||
        !JS_DefineProperty(cx, global, "checkpointNatives", value, JSPROP_ENUMERATE)) {
      JS_ClearPendingException(cx);
      return 0;
    }
  }
  // and the frame windows, as the page's scripts see them (their WindowProxies), in realm order
  JSAutoRealm realm(cx, *js->global);
  JS::RootedValueVector list(cx);
  for (auto& w : js->windows) {
    // (a window of another origin is of another compartment, task 64af4: wrapped into the page's)
    JS::RootedValue win(cx, JS::ObjectValue(*js::ToWindowProxyIfWindow(*w.global)));
    if (!JS_WrapValue(cx, &win) || !list.append(win)) return 0;
  }
  JS::RootedObject array(cx, JS::NewArrayObject(cx, list));
  JS::RootedValue value(cx);
  if (array) value.setObject(*array);
  if (!array || !JS_DefineProperty(cx, *js->global, "checkpointWindowList", value, JSPROP_ENUMERATE)) {
    JS_ClearPendingException(cx);
    return 0;
  }
  return 1;
}

// Two GCs, as Firefox's harness does: the first one purges the zone's cached code pools before it
// finalizes the JIT code in them, so an emptied pool (64 KB) is freed only by the next one.
void mrt_js_gc(MrtJs* js) {
  for (int i = 0; i < 2; i++) {
    JS::PrepareForFullGC(js->cx);
    JS::NonIncrementalGC(js->cx, JS::GCOptions::Normal, JS::GCReason::API);
  }
}

// Whether this is a code coverage run (JS_CODE_COVERAGE_OUTPUT_DIR: the native-binding ledger's
// bare-frame run, whose memory is no measurement). CollectRuntimeStats then crashes measuring a zone's
// script counts table (malloc_usable_size on it), on any page and before task c925a too, so the
// memory reports are left empty.
static bool CoverageRun() {
  static const bool coverage = getenv("JS_CODE_COVERAGE_OUTPUT_DIR") != nullptr;
  return coverage;
}

// CollectRuntimeStats needs an embedder subclass. Each realm's and zone's stats are tagged with
// the realm or zone in `extra`, so the page's can be picked out.
struct Stats : JS::RuntimeStats {
  Stats() : JS::RuntimeStats(malloc_usable_size_of) {}
  static size_t malloc_usable_size_of(const void* p) {
#ifdef __APPLE__
    return malloc_size(p);
#else
    return malloc_usable_size(const_cast<void*>(p));
#endif
  }
  void initExtraRealmStats(JS::Realm* realm, JS::RealmStats* r, const JS::AutoRequireNoGC&) override { r->extra = realm; }
  void initExtraZoneStats(JS::Zone* zone, JS::ZoneStats* z, const JS::AutoRequireNoGC&) override { z->extra = zone; }
};

// The page going idle, as Firefox's content process does once the user is inactive
// (CCGCScheduler::PokeShrinkingGC): a shrinking GC, which shrinks the nursery to its minimum and
// hands every script source waiting for compression to the helper threads (without it a source
// waits for three more major GCs, which a page in the mini runtime never reaches). The finished
// compressions are attached by the sweep of a later GC, so this waits for the helper threads and
// GCs again until the source cache stops shrinking. Returns the milliseconds it waited.
static size_t SourceCacheBytes(MrtJs* js) {
  if (CoverageRun()) return 0;
  Stats stats;
  if (!JS::CollectRuntimeStats(js->cx, &stats, nullptr, false)) return 0;
  return stats.runtime.sharedImmutableStringsCache;
}

size_t mrt_js_idle_gc(MrtJs* js) {
  JS::PrepareForFullGC(js->cx);
  JS::NonIncrementalGC(js->cx, JS::GCOptions::Shrink, JS::GCReason::API);
  size_t before = SourceCacheBytes(js), waited = 0;
  for (int i = 0; i < 20; i++) {
    std::this_thread::sleep_for(std::chrono::milliseconds(100));
    waited += 100;
    JS::PrepareForFullGC(js->cx);
    JS::NonIncrementalGC(js->cx, JS::GCOptions::Shrink, JS::GCReason::API);
    size_t now = SourceCacheBytes(js);
    if (now == before) break;
    before = now;
  }
  return waited;
}

// The interactive page's idle upkeep (realsite --interactive, GAPS A22): one shrinking GC, as
// CCGCScheduler's once the user is inactive, without mrt_js_idle_gc's wait for the source
// compressions, so that it holds the page for the GC only. It decommits the free arenas, which a
// normal GC skips while GCs come often (GCRuntime::shouldDecommit).
// The window scripts' stencils (MrtJs::preludeStencil, bridgeStencil, pieceStencils) dropped: a
// cache that the next window or piece compiles again, as memory pressure drops the style data
// (SPEC decision 14). Reported as malloc's window_stencils while kept.
void mrt_js_drop_window_stencils(MrtJs* js) {
  js->preludeStencil = nullptr;
  js->bridgeStencil = nullptr;
  js->pieceStencils.clear();
}

void mrt_js_shrink_gc(MrtJs* js) {
  mrt_js_drop_window_stencils(js);
  JS::PrepareForFullGC(js->cx);
  JS::NonIncrementalGC(js->cx, JS::GCOptions::Shrink, JS::GCReason::API);
}

static void ToSizes(const JS::ServoSizes& s, MrtJsSizes* out) {
  out->gc_used = s.gcHeapUsed;
  out->gc_unused = s.gcHeapUnused;
  out->gc_admin = s.gcHeapAdmin;
  out->malloc_heap = s.mallocHeap;
  out->non_heap = s.nonHeap;
}

// The whole runtime's memory, not only the page's realm and zone: what `realsite` needs to account
// for its process (GAPS A16). One JSON object, in bytes, grouped by where the bytes physically are:
//   malloc   glibc malloc blocks (measured with malloc_usable_size), by owner
//   chunks   the GC's 1 MiB chunks (tenured arenas and buffer chunks), mapped by SpiderMonkey
//   nursery  the nursery's committed chunks, mapped
//   code     JIT code pools, mapped
// plus the page's realm and zone in the categories Firefox's about:memory uses. Written to `out`
// up to `cap` bytes; returns the length it needed.
// The bytes of the cached window stencils (MrtJs::preludeStencil, bridgeStencil, pieceStencils).
static size_t WindowStencilBytes(MrtJs* js) {
  size_t n = 0;
  if (js->preludeStencil) n += JS::SizeOfStencil(js->preludeStencil.get(), Stats::malloc_usable_size_of);
  if (js->bridgeStencil) n += JS::SizeOfStencil(js->bridgeStencil.get(), Stats::malloc_usable_size_of);
  for (auto& [name, stencil] : js->pieceStencils) {
    if (stencil) n += JS::SizeOfStencil(stencil.get(), Stats::malloc_usable_size_of);
  }
  return n;
}

size_t mrt_js_memory_detail(MrtJs* js, char* out, size_t cap) {
  Stats stats;
  std::string j;
  auto field = [&j](const char* name, size_t v) {
    char b[96];
    snprintf(b, sizeof(b), "%s\"%s\":%zu", j.back() == '{' ? "" : ",", name, v);
    j += b;
  };
  j = "{";
  if (CoverageRun() || !JS::CollectRuntimeStats(js->cx, &stats, nullptr, false)) {
    j += "}";
  } else {
    JS::Realm* realm = JS::GetObjectRealmOrNull(*js->global);
    JS::Zone* zone = JS::GetObjectZone(*js->global);
    const JS::RuntimeSizes& rt = stats.runtime;
    size_t sources = rt.scriptSourceInfo.misc;
    for (auto& n : rt.notableScriptSources) sources += n.misc;
    const JS::GCSizes& g = rt.gc;
    size_t storeBuffer = g.storeBufferVals + g.storeBufferCells + g.storeBufferSlots + g.storeBufferWasmAnyRefs +
                         g.storeBufferWholeCells + g.storeBufferGenerics;

    // malloc by owner. The zone's GC buffers are reported as malloc but live in buffer chunks or in
    // their own mappings (large buffers), so they are left out here.
    j += "\"malloc\":{";
    field("atoms_table", rt.atomsTable);
    field("atoms_mark_bitmaps", rt.atomsMarkBitmaps);
    field("self_host_stencil", rt.selfHostStencil);
    field("script_sources", sources);
    field("script_data", rt.scriptData);
    field("shared_immutable_strings", rt.sharedImmutableStringsCache);
    field("uncompressed_source_cache", rt.uncompressedSourceCache);
    field("shared_intl_data", rt.sharedIntlData);
    field("runtime_object", rt.object);
    field("contexts", rt.contexts);
    field("temporary", rt.temporary);
    field("interpreter_stack", rt.interpreterStack);
    field("jit_lazy_link", rt.jitLazyLink);
    field("wasm_runtime", rt.wasmRuntime);
    field("gc_marker", g.marker);
    field("gc_store_buffer", storeBuffer);
    field("gc_nursery_malloced_buffers", g.nurseryMallocedBuffers);
    // realms and zones: the page's and the others (the atoms zone, the self-hosting realm's)
    JS::ServoSizes pageRealm, pageZone, otherRealms, otherZones;
    size_t pageZoneBuffers = 0, otherZoneBuffers = 0;
    for (auto& r : stats.realmStatsVector) {
      JS::ServoSizes& t = r.extra == realm ? pageRealm : otherRealms;
      r.addToServoSizes(&t);
      for (auto& c : r.notableClasses) c.addToServoSizes(&t);
    }
    for (auto& z : stats.zoneStatsVector) {
      JS::ServoSizes& t = z.extra == zone ? pageZone : otherZones;
      z.addToServoSizes(&t);
      for (auto& str : z.notableStrings) str.addToServoSizes(&t);
      (z.extra == zone ? pageZoneBuffers : otherZoneBuffers) += z.gcBuffers.totalSize();
    }
    // the strings of the zones other than the page's (the atoms zone's are the atoms), GC heap and
    // malloc: Firefox's report lists the atoms zone as a zone of its own (GAPS B89)
    size_t otherStrings = 0;
    for (auto& z : stats.zoneStatsVector) {
      if (z.extra == zone) continue;
      otherStrings += z.stringInfo.gcHeapLatin1 + z.stringInfo.gcHeapTwoByte + z.stringInfo.mallocHeapLatin1 + z.stringInfo.mallocHeapTwoByte;
      for (auto& str : z.notableStrings)
        otherStrings += str.gcHeapLatin1 + str.gcHeapTwoByte + str.mallocHeapLatin1 + str.mallocHeapTwoByte;
    }
    field("page_realm", pageRealm.mallocHeap);
    field("page_zone", pageZone.mallocHeap - pageZoneBuffers);
    field("other_realms", otherRealms.mallocHeap);
    field("other_zones", otherZones.mallocHeap - otherZoneBuffers);
    // the window scripts' stencils, compiled once for every window of the page (prelude.js and
    // bridge.js) and for each bridge.js piece at its first use; kept until memory pressure
    // (mrt_js_drop_window_stencils) or the interactive page's idle upkeep (mrt_js_shrink_gc)
    field("window_stencils", WindowStencilBytes(js));
    j += "}";

    // the GC heap's chunks, as Firefox's js-main-runtime-gc-heap-committed splits them
    const JS::ZoneStats& zt = stats.zTotals;
    j += ",\"chunks\":{";
    field("total", stats.gcHeapChunkTotal);
    field("decommitted", stats.gcHeapDecommittedPages);
    field("unused_chunks", stats.gcHeapUnusedChunks);
    field("unused_arenas", stats.gcHeapUnusedArenas);
    field("chunk_admin", stats.gcHeapChunkAdmin);
    field("arena_admin", zt.gcHeapArenaAdmin);
    field("unused_gc_things", zt.unusedGCThings.totalSize());
    field("gc_things", stats.gcHeapGCThings);
    field("buffers_used", zt.gcBuffers.usedBytes);
    field("buffers_free", zt.gcBuffers.freeBytes);
    field("buffers_admin", zt.gcBuffers.adminBytes);
    field("buffer_chunks", zt.gcBuffers.totalChunks);
    field("buffer_large_allocs", zt.gcBuffers.largeAllocs);
    j += "}";

    j += ",\"other_zones\":{";
    field("strings", otherStrings);
    j += "}";

    j += ",\"mapped\":{";
    field("nursery_committed", g.nurseryCommitted);
    size_t code = zt.code.ion + zt.code.baseline + zt.code.regexp + zt.code.other + zt.code.unused;
    field("jit_code", code);
    field("jit_code_unused", zt.code.unused);
    j += "}";

    // the page's realm and zone, in Firefox's names (what a window's js-realm and js-zone hold)
    const JS::RealmStats* pr = nullptr;
    const JS::ZoneStats* pz = nullptr;
    for (auto& r : stats.realmStatsVector)
      if (r.extra == realm) pr = &r;
    for (auto& z : stats.zoneStatsVector)
      if (z.extra == zone) pz = &z;
    j += ",\"page\":{";
    if (pr) {
      JS::ServoSizes objects;
      pr->classInfo.addToServoSizes(&objects);
      for (auto& c : pr->notableClasses) c.addToServoSizes(&objects);
      field("objects", objects.gcHeapUsed + objects.mallocHeap + objects.nonHeap);
      field("scripts_gc_heap", pr->scriptsGCHeap + pr->scriptsGCBuffers);
      field("baseline_data", pr->baselineData);
      field("ion_data", pr->ionData);
      field("jit_scripts", pr->jitScripts);
      field("alloc_sites", pr->allocSites);
      field("realm_tables", pr->realmObject + pr->realmTables + pr->innerViewsTable + pr->objectMetadataTable +
                                pr->savedStacksSet + pr->nonSyntacticLexicalScopesTable);
    }
    if (pz) {
      size_t strings = pz->stringInfo.gcHeapLatin1 + pz->stringInfo.gcHeapTwoByte + pz->stringInfo.mallocHeapLatin1 +
                       pz->stringInfo.mallocHeapTwoByte;
      for (auto& s : pz->notableStrings)
        strings += s.gcHeapLatin1 + s.gcHeapTwoByte + s.mallocHeapLatin1 + s.mallocHeapTwoByte;
      field("strings", strings);
      const auto& sh = pz->shapeInfo;
      field("shapes", sh.shapesGCHeapShared + sh.shapesGCHeapDict + sh.shapesGCHeapBase + sh.shapesMallocHeapCache +
                          pz->shapeTables + pz->initialPropMapTable);
      field("prop_maps", pz->compactPropMapsGCHeap + pz->normalPropMapsGCHeap + pz->dictPropMapsGCHeap +
                             pz->propMapChildren + pz->propMapTables);
      field("scopes", pz->scopesGCHeap + pz->scopesGCBuffers);
      field("jit_zone", pz->jitZone + pz->cacheIRStubs + pz->jitCodesGCHeap);
      field("regexp", pz->regExpSharedsGCHeap + pz->regExpSharedsMallocHeap + pz->regexpZone);
      field("unused_gc_things", pz->unusedGCThings.totalSize());
      field("arena_admin", pz->gcHeapArenaAdmin);
      field("unique_id_map", pz->uniqueIdMap);
      field("buffers_free_admin", pz->gcBuffers.freeBytes + pz->gcBuffers.adminBytes);
    }
    j += "}";

    // The C++ side of the bindings, so that a native binding's state is never memory no report shows
    // (NATIVE-DOM-BINDINGS.md, "Lifetime, hibernation and memory accounting"). Allocated capacity, not
    // only live entries. Each A27 stage that adds native state adds its tables here.
    j += ",\"native_bindings\":{";
    field("wrapper_cache", js->cache.capacity() * sizeof(JS::Heap<JSObject*>) + js->preserved.capacity());
    field("wrapper_cache_entries", js->cache.size());
    field("windows", js->windows.capacity() * sizeof(MrtJs::FrameWindow));
    field("window_records", js->windows.size());
    field("live_boundaries", js->ranges.capacity() * sizeof(void*));
    field("live_boundary_records", js->ranges.size());
    field("xpath_results", js->xpathResults.capacity() * sizeof(void*));
    field("signal_slots", js->signalSlots.capacity() * sizeof(uint32_t));
    field("piece_stencils", js->pieceStencils.size());
    // the registry's per-realm records (native_interfaces.h), every thread's
    field("realm_bindings", sRealmBindingsBytes.load());
    field("realm_binding_records", sRealmBindingsLive.load());
    // AbortSignal states (native_abort.h, task c925a), every thread's
    field("abort_signals", sAbortSignalBytes.load());
    field("abort_signal_records", sAbortSignalsLive.load());
    // the targets' listener lists (native_listeners.h), every thread's
    field("listener_lists", sListenerListBytes.load());
    field("listener_list_records", sListenerListsLive.load());
    // the native lists' states (native_lists.h), every thread's, and this context's list table
    field("lists", sNativeListBytes.load());
    field("list_records", sNativeListsLive.load());
    {
      size_t bytes = js->lists.bucket_count() * sizeof(void*);
      for (auto& [key, e] : js->lists) bytes += sizeof(e) + key.capacity() + 2 * sizeof(void*);
      field("list_table", bytes);
      field("list_table_entries", js->lists.size());
    }
    // the reflected attributes' specs (native_html.h), the process's
    field("reflect_specs", ReflectSpecBytes());
    field("reflect_spec_records", sReflectSpecs.size());
    j += "}}";
  }
  if (cap) {
    size_t n = j.size() < cap - 1 ? j.size() : cap - 1;
    memcpy(out, j.data(), n);
    out[n] = 0;
  }
  return j.size();
}

void mrt_js_memory(MrtJs* js, MrtJsMemory* out) {
  memset(out, 0, sizeof(*out));
  Stats stats;
  if (CoverageRun() || !JS::CollectRuntimeStats(js->cx, &stats, nullptr, false)) return;
  // The page's realm and zone are the ones of its global; the others are the runtime's own (the
  // atoms zone), which Firefox reports outside the window too.
  JS::Realm* realm = JS::GetObjectRealmOrNull(*js->global);
  JS::Zone* zone = JS::GetObjectZone(*js->global);
  JS::ServoSizes rs, zs;
  for (auto& r : stats.realmStatsVector) {
    if (getenv("MRT_JS_STATS")) {
      JS::ServoSizes t;
      r.addToServoSizes(&t);
      fprintf(stderr, "realm %p (page %p): used %zu malloc %zu\n", r.extra, (void*)realm, t.gcHeapUsed, t.mallocHeap);
    }
    if (r.extra == realm) {
      r.addToServoSizes(&rs);
      // the classes big enough to be "notable" were moved out of classInfo
      for (auto& c : r.notableClasses) c.addToServoSizes(&rs);
    }
    // every realm's notable classes (a frame window's too: bench/native-bindings/run_memory.py)
    {
      if (getenv("MRT_JS_STATS")) {
        JS::ServoSizes other, all;
        r.classInfo.addToServoSizes(&other);
        r.addToServoSizes(&all);
        auto total = [](const JS::ServoSizes& t) { return t.gcHeapUsed + t.gcHeapUnused + t.gcHeapAdmin + t.mallocHeap + t.nonHeap; };
        fprintf(stderr, "realm detail: other classes %zu, non-class (scripts, tables) %zu\n", total(other), total(all) - total(other));
        for (auto& c : r.notableClasses) {
          JS::ServoSizes t;
          c.addToServoSizes(&t);
          fprintf(stderr, "  class %s: %zu (gc %zu)\n", c.className_.get(), total(t), t.gcHeapUsed);
        }
      }
    }
  }
  for (auto& z : stats.zoneStatsVector) {
    if (getenv("MRT_JS_STATS")) {
      JS::ServoSizes t;
      z.addToServoSizes(&t);
      fprintf(stderr, "zone %p (page %p): used %zu unused %zu malloc %zu; buffers used %zu free %zu admin %zu; jitZone %zu regexpZone %zu zoneObject %zu uniqueIdMap %zu shapeTables %zu cacheIR %zu\n", z.extra, (void*)zone, t.gcHeapUsed, t.gcHeapUnused, t.mallocHeap, z.gcBuffers.usedBytes, z.gcBuffers.freeBytes, z.gcBuffers.adminBytes, z.jitZone, z.regexpZone, z.zoneObject, z.uniqueIdMap, z.shapeTables, z.cacheIRStubs);
    }
    if (z.extra == zone) {
      z.addToServoSizes(&zs);
      for (auto& str : z.notableStrings) str.addToServoSizes(&zs);
      // Firefox's ReportZoneStats reports every field but the zone's GC buffer allocator: the bytes
      // in use are already in the realm, as each object's slots and elements (objects/gc-buffers),
      // and the free and admin bytes are not put under the window. Taken out to match.
      zs.mallocHeap -= z.gcBuffers.usedBytes + z.gcBuffers.freeBytes + z.gcBuffers.adminBytes;
      out->zone_buffer_slack = z.gcBuffers.freeBytes + z.gcBuffers.adminBytes;
      if (getenv("MRT_JS_STATS")) {
        // the page's zone under the names Firefox's ReportZoneStats uses, in bytes
        const auto& u = z.unusedGCThings;
        const auto& c = z.code;
        fprintf(stderr,
                "zone detail: unused-gc-things object %zu script %zu shape %zu baseShape %zu getterSetter %zu propMap %zu "
                "string %zu symbol %zu jitcode %zu scope %zu regExpShared %zu\n"
                "  code ion %zu baseline %zu regexp %zu other %zu unused %zu; jit-codes-gc-heap %zu\n"
                "  arena-admin %zu; strings gc %zu malloc %zu; shapes gc %zu %zu %zu malloc %zu; prop maps gc %zu %zu %zu "
                "malloc %zu %zu; getter-setters %zu; scopes %zu; regexp-shareds %zu %zu\n"
                "  malloc: zoneObject %zu regexpZone %zu jitZone %zu cacheIR %zu objectFuses %zu uniqueIdMap %zu "
                "initialPropMapTable %zu shapeTables %zu compartmentObjects %zu ccwTables %zu compartmentsPrivate %zu "
                "scriptCounts %zu\n",
                u.object, u.script, u.shape, u.baseShape, u.getterSetter, u.propMap, u.string, u.symbol, u.jitcode,
                u.scope, u.regExpShared, c.ion, c.baseline, c.regexp, c.other, c.unused, z.jitCodesGCHeap,
                z.gcHeapArenaAdmin, z.stringInfo.gcHeapLatin1 + z.stringInfo.gcHeapTwoByte,
                z.stringInfo.mallocHeapLatin1 + z.stringInfo.mallocHeapTwoByte, z.shapeInfo.shapesGCHeapShared,
                z.shapeInfo.shapesGCHeapDict, z.shapeInfo.shapesGCHeapBase, z.shapeInfo.shapesMallocHeapCache,
                z.compactPropMapsGCHeap, z.normalPropMapsGCHeap, z.dictPropMapsGCHeap, z.propMapChildren,
                z.propMapTables, z.getterSettersGCHeap, z.scopesGCHeap, z.regExpSharedsGCHeap,
                z.regExpSharedsMallocHeap, z.zoneObject, z.regexpZone, z.jitZone, z.cacheIRStubs, z.objectFuses,
                z.uniqueIdMap, z.initialPropMapTable, z.shapeTables, z.compartmentObjects,
                z.crossCompartmentWrappersTables, z.compartmentsPrivateData, z.scriptCountsMap);
      }
    }
  }
  if (getenv("MRT_JS_STATS")) {
    JS::ServoSizes t;
    stats.realmTotals.addToServoSizes(&t);
    stats.zTotals.addToServoSizes(&t);
    fprintf(stderr, "totals: used %zu malloc %zu; chunk total %zu\n", t.gcHeapUsed, t.mallocHeap, stats.gcHeapChunkTotal);
  }
  ToSizes(rs, &out->realm);
  ToSizes(zs, &out->zone);
  out->wrapper_cache = js->cache.capacity() * sizeof(JS::Heap<JSObject*>) + js->preserved.capacity();
  for (size_t i = 0; i < js->cache.size(); i++) {
    if (js->cache[i].unbarrieredGet()) {
      out->reflectors++;
      out->preserved += js->preserved[i];
    }
  }
}
