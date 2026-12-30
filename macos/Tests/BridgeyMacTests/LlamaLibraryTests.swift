import llama
import XCTest
@testable import BridgeyMac

/// The app finds llama.cpp's functions by name, so nothing else would notice an update that changes one.
final class LlamaLibraryTests: XCTestCase {
    /// This does not compile when a function no longer has the type the app calls it with.
    func testTheFunctionsHaveTheTypesTheAppCallsThemWith() {
        let functions: [Any] = [
            llama_log_set as LlamaLibrary.LogSet, llama_backend_init as LlamaLibrary.BackendInit,
            llama_model_default_params as LlamaLibrary.ModelDefaultParams, llama_model_load_from_file as LlamaLibrary.ModelLoad,
            llama_model_free as LlamaLibrary.ModelFree, llama_model_get_vocab as LlamaLibrary.ModelGetVocab,
            llama_model_chat_template as LlamaLibrary.ModelChatTemplate, llama_context_default_params as LlamaLibrary.ContextDefaultParams,
            llama_init_from_model as LlamaLibrary.ContextInit, llama_free as LlamaLibrary.ContextFree,
            llama_get_memory as LlamaLibrary.GetMemory, llama_memory_clear as LlamaLibrary.MemoryClear,
            llama_decode as LlamaLibrary.Decode, llama_batch_get_one as LlamaLibrary.BatchGetOne,
            llama_sampler_chain_default_params as LlamaLibrary.ChainDefaultParams, llama_sampler_chain_init as LlamaLibrary.ChainInit,
            llama_sampler_chain_add as LlamaLibrary.ChainAdd, llama_sampler_init_greedy as LlamaLibrary.SamplerInitGreedy,
            llama_sampler_free as LlamaLibrary.SamplerFree, llama_sampler_reset as LlamaLibrary.SamplerReset,
            llama_sampler_sample as LlamaLibrary.SamplerSample, llama_vocab_is_eog as LlamaLibrary.VocabIsEnd,
            llama_tokenize as LlamaLibrary.Tokenize, llama_token_to_piece as LlamaLibrary.TokenToPiece,
            llama_chat_apply_template as LlamaLibrary.ApplyTemplate,
        ]
        XCTAssertEqual(functions.count, 25)
    }

    func testOlderSystemsAreRefusedInOneLineAndThisOneFindsEveryFunction() {
        for (major, minor, supported) in [(13, 0, false), (13, 2, false), (13, 3, true), (14, 0, true)] {
            XCTAssertEqual(localCodeModelSupported(OperatingSystemVersion(majorVersion: major, minorVersion: minor, patchVersion: 0)), supported)
        }
        var display = CodeModelDisplay()
        display.available = false
        display.needsNewerMacOS = true
        XCTAssertEqual(CodeModelText.detail(display), "Needs macOS 13.3 or later")
        XCTAssertEqual(LlamaLibrary.shared != nil, localCodeModelSupported())
        // Before the download the row says how big it is: the pinned file's own size.
        XCTAssertEqual(CodeModelText.detail(CodeModelDisplay(manifest: CodeModelManifest.pinned[0])), "253 MB")
    }
}
