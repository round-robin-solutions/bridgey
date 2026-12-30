import CoreMedia
import ImageIO
import ReplayKit

/// iOS runs this while the person shares the screen with Bridgey (docs/ios.md, "This device's screen"). It gets the screen's
/// pictures and passes them on; sound is not shared.
final class SampleHandler: RPBroadcastSampleHandler {
    private var session: BroadcastSession?

    override func broadcastStarted(withSetupInfo setupInfo: [String: NSObject]?) {
        let session = BroadcastSession()
        // iOS shows the text in its own alert.
        session.onEnd = { [weak self] text in
            self?.finishBroadcastWithError(NSError(domain: "in.roundrobin.bridgey.broadcast", code: 1,
                                                   userInfo: [NSLocalizedDescriptionKey: text, NSLocalizedFailureReasonErrorKey: text]))
        }
        self.session = session
        session.start()
    }

    override func broadcastPaused() { session?.pause() }

    override func broadcastResumed() { session?.resume() }

    override func broadcastFinished() {
        session?.ended()
        session = nil
    }

    override func processSampleBuffer(_ sampleBuffer: CMSampleBuffer, with sampleBufferType: RPSampleBufferType) {
        guard sampleBufferType == .video else { return }
        let value = CMGetAttachment(sampleBuffer, key: RPVideoSampleOrientationKey as CFString, attachmentModeOut: nil) as? NSNumber
        session?.video(sampleBuffer, orientation: value.flatMap { CGImagePropertyOrientation(rawValue: $0.uint32Value) } ?? .up)
    }
}
