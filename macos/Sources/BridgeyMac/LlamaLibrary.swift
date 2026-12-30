import Darwin
import llama

/// llama.cpp's functions, found when the code model first loads. The framework is built for macOS 13.3 and uses a part of
/// Accelerate that came with it: linked in the usual way, it would keep the whole app from starting on 13.0 to 13.2.
/// `import llama` is for the types only: a direct call links it again, and build-app.sh refuses that.
final class LlamaLibrary: @unchecked Sendable {
    typealias Token = llama_token
    typealias Sampler = UnsafeMutablePointer<llama_sampler>

    typealias LogSet = @convention(c) (ggml_log_callback?, UnsafeMutableRawPointer?) -> Void
    typealias BackendInit = @convention(c) () -> Void
    typealias ModelDefaultParams = @convention(c) () -> llama_model_params
    typealias ModelLoad = @convention(c) (UnsafePointer<CChar>?, llama_model_params) -> OpaquePointer?
    typealias ModelFree = @convention(c) (OpaquePointer?) -> Void
    typealias ModelGetVocab = @convention(c) (OpaquePointer?) -> OpaquePointer?
    typealias ModelChatTemplate = @convention(c) (OpaquePointer?, UnsafePointer<CChar>?) -> UnsafePointer<CChar>?
    typealias ContextDefaultParams = @convention(c) () -> llama_context_params
    typealias ContextInit = @convention(c) (OpaquePointer?, llama_context_params) -> OpaquePointer?
    typealias ContextFree = @convention(c) (OpaquePointer?) -> Void
    typealias GetMemory = @convention(c) (OpaquePointer?) -> llama_memory_t?
    typealias MemoryClear = @convention(c) (llama_memory_t?, Bool) -> Void
    typealias Decode = @convention(c) (OpaquePointer?, llama_batch) -> Int32
    typealias BatchGetOne = @convention(c) (UnsafeMutablePointer<llama_token>?, Int32) -> llama_batch
    typealias ChainDefaultParams = @convention(c) () -> llama_sampler_chain_params
    typealias ChainInit = @convention(c) (llama_sampler_chain_params) -> Sampler?
    typealias ChainAdd = @convention(c) (Sampler?, Sampler?) -> Void
    typealias SamplerInitGreedy = @convention(c) () -> Sampler?
    typealias SamplerFree = @convention(c) (Sampler?) -> Void
    typealias SamplerReset = @convention(c) (Sampler?) -> Void
    typealias SamplerSample = @convention(c) (Sampler?, OpaquePointer?, Int32) -> llama_token
    typealias VocabIsEnd = @convention(c) (OpaquePointer?, llama_token) -> Bool
    typealias Tokenize = @convention(c) (OpaquePointer?, UnsafePointer<CChar>?, Int32, UnsafeMutablePointer<llama_token>?, Int32, Bool, Bool) -> Int32
    typealias TokenToPiece = @convention(c) (OpaquePointer?, llama_token, UnsafeMutablePointer<CChar>?, Int32, Int32, Bool) -> Int32
    typealias ApplyTemplate = @convention(c) (UnsafePointer<CChar>?, UnsafePointer<llama_chat_message>?, Int, Bool, UnsafeMutablePointer<CChar>?, Int32) -> Int32

    let modelDefaultParams: ModelDefaultParams
    let modelLoad: ModelLoad
    let modelFree: ModelFree
    let modelGetVocab: ModelGetVocab
    let modelChatTemplate: ModelChatTemplate
    let contextDefaultParams: ContextDefaultParams
    let contextInit: ContextInit
    let contextFree: ContextFree
    let getMemory: GetMemory
    let memoryClear: MemoryClear
    let decode: Decode
    let batchGetOne: BatchGetOne
    let chainDefaultParams: ChainDefaultParams
    let chainInit: ChainInit
    let chainAdd: ChainAdd
    let samplerInitGreedy: SamplerInitGreedy
    let samplerFree: SamplerFree
    let samplerReset: SamplerReset
    let samplerSample: SamplerSample
    let vocabIsEnd: VocabIsEnd
    let tokenize: Tokenize
    let tokenToPiece: TokenToPiece
    let applyTemplate: ApplyTemplate

    /// Nil before macOS 13.3. Loaded once and kept. Its log is switched off, so message text can never reach one.
    static let shared: LlamaLibrary? = localCodeModelSupported() ? LlamaLibrary() : nil

    private init?() {
        // The app's Frameworks folder; next to the binary in a build without an app.
        guard let handle = dlopen("@rpath/llama.framework/Versions/Current/llama", RTLD_NOW | RTLD_LOCAL) else { return nil }
        func symbol<T>(_ name: String, as type: T.Type = T.self) -> T? { dlsym(handle, name).map { unsafeBitCast($0, to: type) } }
        guard let logSet = symbol("llama_log_set", as: LogSet.self),
              let backendInit = symbol("llama_backend_init", as: BackendInit.self),
              let modelDefaultParams = symbol("llama_model_default_params", as: ModelDefaultParams.self),
              let modelLoad = symbol("llama_model_load_from_file", as: ModelLoad.self),
              let modelFree = symbol("llama_model_free", as: ModelFree.self),
              let modelGetVocab = symbol("llama_model_get_vocab", as: ModelGetVocab.self),
              let modelChatTemplate = symbol("llama_model_chat_template", as: ModelChatTemplate.self),
              let contextDefaultParams = symbol("llama_context_default_params", as: ContextDefaultParams.self),
              let contextInit = symbol("llama_init_from_model", as: ContextInit.self),
              let contextFree = symbol("llama_free", as: ContextFree.self),
              let getMemory = symbol("llama_get_memory", as: GetMemory.self),
              let memoryClear = symbol("llama_memory_clear", as: MemoryClear.self),
              let decode = symbol("llama_decode", as: Decode.self),
              let batchGetOne = symbol("llama_batch_get_one", as: BatchGetOne.self),
              let chainDefaultParams = symbol("llama_sampler_chain_default_params", as: ChainDefaultParams.self),
              let chainInit = symbol("llama_sampler_chain_init", as: ChainInit.self),
              let chainAdd = symbol("llama_sampler_chain_add", as: ChainAdd.self),
              let samplerInitGreedy = symbol("llama_sampler_init_greedy", as: SamplerInitGreedy.self),
              let samplerFree = symbol("llama_sampler_free", as: SamplerFree.self),
              let samplerReset = symbol("llama_sampler_reset", as: SamplerReset.self),
              let samplerSample = symbol("llama_sampler_sample", as: SamplerSample.self),
              let vocabIsEnd = symbol("llama_vocab_is_eog", as: VocabIsEnd.self),
              let tokenize = symbol("llama_tokenize", as: Tokenize.self),
              let tokenToPiece = symbol("llama_token_to_piece", as: TokenToPiece.self),
              let applyTemplate = symbol("llama_chat_apply_template", as: ApplyTemplate.self) else {
            dlclose(handle)
            return nil
        }
        self.modelDefaultParams = modelDefaultParams
        self.modelLoad = modelLoad
        self.modelFree = modelFree
        self.modelGetVocab = modelGetVocab
        self.modelChatTemplate = modelChatTemplate
        self.contextDefaultParams = contextDefaultParams
        self.contextInit = contextInit
        self.contextFree = contextFree
        self.getMemory = getMemory
        self.memoryClear = memoryClear
        self.decode = decode
        self.batchGetOne = batchGetOne
        self.chainDefaultParams = chainDefaultParams
        self.chainInit = chainInit
        self.chainAdd = chainAdd
        self.samplerInitGreedy = samplerInitGreedy
        self.samplerFree = samplerFree
        self.samplerReset = samplerReset
        self.samplerSample = samplerSample
        self.vocabIsEnd = vocabIsEnd
        self.tokenize = tokenize
        self.tokenToPiece = tokenToPiece
        self.applyTemplate = applyTemplate
        logSet({ _, _, _ in }, nil)
        backendInit()
    }
}
