import CoreMedia
import CoreVideo
import Foundation
import ImageIO
import VideoToolbox

/// The size a screen is sent at: its long side at most `longSide`, never enlarged, both sides even (docs/protocol.md
/// "Geometry").
enum ShareSize {
    struct Size: Equatable, Sendable {
        var width: Int
        var height: Int
    }

    static func fit(width: Int, height: Int, longSide: Int) -> Size {
        let scale = min(1, Double(longSide) / Double(max(width, height, 1)))
        // The small addition keeps a side that is exactly the limit from rounding to two pixels less.
        func side(_ value: Int) -> Int { max(16, Int((Double(value) * scale / 2 + 1e-6).rounded(.down)) * 2) }
        return Size(width: side(width), height: side(height))
    }
}

/// An encoder's access unit as the session sends it: Annex B, a key frame starting with its SPS and PPS.
enum AnnexB {
    private static let startCode: [UInt8] = [0, 0, 0, 1]

    static func frame(from sample: CMSampleBuffer) -> (data: Data, key: Bool)? {
        guard let block = CMSampleBufferGetDataBuffer(sample), let format = CMSampleBufferGetFormatDescription(sample) else { return nil }
        let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false) as? [[CFString: Any]]
        let key = attachments?.first?[kCMSampleAttachmentKey_NotSync] as? Bool != true

        var data = Data()
        if key {
            var count = 0
            var header: Int32 = 0
            guard CMVideoFormatDescriptionGetH264ParameterSetAtIndex(format, parameterSetIndex: 0, parameterSetPointerOut: nil, parameterSetSizeOut: nil,
                                                                     parameterSetCountOut: &count, nalUnitHeaderLengthOut: &header) == noErr,
                  count >= 2, header == 4 else { return nil }
            for index in 0..<count {
                var pointer: UnsafePointer<UInt8>?
                var size = 0
                guard CMVideoFormatDescriptionGetH264ParameterSetAtIndex(format, parameterSetIndex: index, parameterSetPointerOut: &pointer, parameterSetSizeOut: &size,
                                                                         parameterSetCountOut: nil, nalUnitHeaderLengthOut: nil) == noErr, let pointer else { return nil }
                data.append(contentsOf: startCode)
                data.append(pointer, count: size)
            }
        }
        let start = data.count
        let length = CMBlockBufferGetDataLength(block)
        guard length > 4 else { return nil }
        data.append(Data(count: length))
        let copied = data.withUnsafeMutableBytes { raw in
            CMBlockBufferCopyDataBytes(block, atOffset: 0, dataLength: length, destination: raw.baseAddress! + start)
        }
        guard copied == kCMBlockBufferNoErr, replaceLengths(in: &data, from: start) else { return nil }
        return (data, key)
    }

    /// Each NAL unit's 4-byte length becomes a start code, in place. False when the lengths don't add up.
    static func replaceLengths(in data: inout Data, from start: Int) -> Bool {
        data.withUnsafeMutableBytes { raw in
            let bytes = raw.bindMemory(to: UInt8.self)
            var at = start
            while at < bytes.count {
                guard at + 4 < bytes.count else { return false }
                let length = Int(bytes[at]) << 24 | Int(bytes[at + 1]) << 16 | Int(bytes[at + 2]) << 8 | Int(bytes[at + 3])
                guard length > 0, at + 4 + length <= bytes.count else { return false }
                for i in 0..<4 { bytes[at + i] = startCode[i] }
                at += 4 + length
            }
            return true
        }
    }
}

/// The pictures an encoder session still has, at most `limit`. A session that is let go may drop its pictures without
/// a word, so they are counted per session and a new one starts from none.
struct PicturesInFlight {
    let limit: Int
    private(set) var count = 0
    private var session = 0

    init(limit: Int) { self.limit = limit }

    /// The session a picture goes to, or nil while that one has enough.
    mutating func add() -> Int? {
        guard count < limit else { return nil }
        count += 1
        return session
    }

    /// False for a picture of a session that is gone.
    mutating func done(_ session: Int) -> Bool {
        guard session == self.session else { return false }
        count -= 1
        return true
    }

    mutating func startOver() {
        session += 1
        count = 0
    }
}

/// This device's screen as H.264: scaled down, turned upright and encoded, all in hardware through VideoToolbox.
///
/// Memory is what limits a broadcast extension (iOS ends it at about 50 MB), so nothing queues here. A full-size picture
/// from ReplayKit is drawn into a small buffer at once and never kept, each pool holds a few small buffers, and at most
/// two pictures are with the encoder. A picture that comes too soon only replaces the latest one, which goes on the next
/// `refresh`, so the last change on the screen always arrives. A still screen costs nothing.
///
/// Used from one queue. `onFrame` and `onFailure` come on VideoToolbox's threads.
final class ScreenEncoder: @unchecked Sendable {
    struct Frame: Sendable {
        var data: Data
        var key: Bool
        /// The picture's time on the host clock.
        var captured: CMTime
        var captureMicros: Int64 { max(0, Int64(CMTimeGetSeconds(captured) * 1_000_000)) }
        var ageMs: UInt32 { UInt32(max(0, min(60_000, CMTimeGetSeconds(CMClockGetTime(CMClockGetHostTimeClock()) - captured) * 1_000))) }
    }

    static let framesPerSecond = 30
    /// Encoder errors in a row before the share gives up.
    private static let maxFailures = 10

    var onFrame: @Sendable (Frame) -> Void = { _ in }
    var onFailure: @Sendable () -> Void = {}

    private let longSide: Int
    /// The upright size being sent.
    private(set) var size: ShareSize.Size?
    private var bitrate = 4_000_000
    private var needsKey = true

    private var scaler: VTPixelTransferSession?
    private var rotator: VTPixelRotationSession?
    private var rotation = Turn.none
    private var scaledPool: Pool?
    private var turnedPool: Pool?
    private var session: VTCompressionSession?
    /// The encoder gives each picture out before it takes the next. One that cannot promise that is waited for.
    private var givesAtOnce = false

    private var latest: CVPixelBuffer?
    private var latestTime = CMTime.invalid
    /// `latest` has not been encoded yet.
    private var fresh = false
    private var lastEncoded = CMTime.invalid

    private let lock = NSLock()
    private var pending = PicturesInFlight(limit: 2)
    private var failures = 0

    init(longSide: Int) {
        self.longSide = longSide
    }

    deinit { invalidate() }

    func invalidate() {
        endSession()
        if let scaler { VTPixelTransferSessionInvalidate(scaler) }
        scaler = nil
        if let rotator { VTPixelRotationSessionInvalidate(rotator) }
        rotator = nil
        rotation = .none
        latest = nil
        scaledPool = nil
        turnedPool = nil
    }

    private func endSession() {
        // First, because closing the encoder brings out what it still holds, in the old size.
        lock.withLock { pending.startOver() }
        if let session { VTCompressionSessionInvalidate(session) }
        session = nil
    }

    // MARK: Pictures

    /// How a picture is turned upright.
    private enum Turn: Equatable {
        case none, clockwise, anticlockwise, half

        init(_ orientation: CGImagePropertyOrientation) {
            switch orientation {
            case .right, .rightMirrored: self = .clockwise
            case .left, .leftMirrored: self = .anticlockwise
            case .down, .downMirrored: self = .half
            default: self = .none
            }
        }

        var value: CFString {
            switch self {
            case .none: kVTRotation_0
            case .clockwise: kVTRotation_CW90
            case .anticlockwise: kVTRotation_CCW90
            case .half: kVTRotation_180
            }
        }
    }

    /// The next picture from ReplayKit, which is always upright for the device held in portrait; `orientation` says how to
    /// turn it. True when the upright size changed (the first picture, or the device was turned).
    func take(_ source: CVPixelBuffer, orientation: CGImagePropertyOrientation, time: CMTime) -> Bool {
        let turn = Turn(orientation)
        let sideways = turn == .clockwise || turn == .anticlockwise
        let (width, height) = (CVPixelBufferGetWidth(source), CVPixelBufferGetHeight(source))
        let scaled = ShareSize.fit(width: width, height: height, longSide: longSide)
        let upright = sideways ? ShareSize.Size(width: scaled.height, height: scaled.width) : scaled

        guard let small = scale(source, to: scaled), let picture = turn == .none ? small : rotate(small, by: turn, to: upright) else { return false }
        latest = picture
        latestTime = time
        fresh = true
        guard upright != size else { return false }
        size = upright
        endSession()
        needsKey = true
        return true
    }

    private func scale(_ source: CVPixelBuffer, to size: ShareSize.Size) -> CVPixelBuffer? {
        if scaler == nil { VTPixelTransferSessionCreate(allocator: kCFAllocatorDefault, pixelTransferSessionOut: &scaler) }
        if scaledPool?.size != size { scaledPool = Pool(size: size) }
        guard let scaler, let target = scaledPool?.buffer(), VTPixelTransferSessionTransferImage(scaler, from: source, to: target) == noErr else { return nil }
        return target
    }

    private func rotate(_ source: CVPixelBuffer, by turn: Turn, to size: ShareSize.Size) -> CVPixelBuffer? {
        if rotator == nil { VTPixelRotationSessionCreate(kCFAllocatorDefault, &rotator) }
        guard let rotator else { return nil }
        if rotation != turn {
            VTSessionSetProperty(rotator, key: kVTPixelRotationPropertyKey_Rotation, value: turn.value)
            rotation = turn
        }
        if turnedPool?.size != size { turnedPool = Pool(size: size) }
        guard let target = turnedPool?.buffer(), VTPixelRotationSessionRotateImage(rotator, source, target) == noErr else { return nil }
        return target
    }

    // MARK: Encoding

    func requestKeyFrame() { needsKey = true }

    func setBitrate(_ bitsPerSecond: Int) {
        guard bitsPerSecond != bitrate else { return }
        bitrate = bitsPerSecond
        if let session { applyBitrate(session) }
    }

    /// Encodes the latest picture if it is new and the last one is at least a thirtieth of a second old.
    func encodeIfDue() {
        guard fresh else { return }
        if lastEncoded.isValid, CMTimeGetSeconds(latestTime - lastEncoded) < 1 / Double(Self.framesPerSecond) - 0.004 { return }
        encode(at: latestTime)
    }

    /// Ten times a second: a picture that came too soon, or a key frame somebody waits for while the screen stands still.
    func refresh() {
        guard fresh || needsKey else { return }
        encode(at: CMClockGetTime(CMClockGetHostTimeClock()))
    }

    private func encode(at time: CMTime) {
        guard let picture = latest, let session = session ?? makeSession(), let ticket = lock.withLock({ pending.add() }) else { return }
        // Times only go up, also when a still picture is encoded again.
        let stamp = lastEncoded.isValid && time <= lastEncoded ? lastEncoded + CMTime(value: 1, timescale: 1_000) : time
        let key = needsKey
        let properties = key ? [kVTEncodeFrameOptionKey_ForceKeyFrame: kCFBooleanTrue] as CFDictionary : nil
        let status = VTCompressionSessionEncodeFrame(session, imageBuffer: picture, presentationTimeStamp: stamp, duration: .invalid,
                                                     frameProperties: properties, infoFlagsOut: nil) { [weak self] status, _, sample in
            self?.encoded(status, sample, time, ticket)
        }
        guard status == noErr else {
            // The hardware encoder went away (another app took it, or iOS reset it): a new one starts with a key frame.
            endSession()
            needsKey = true
            failed()
            return
        }
        fresh = false
        needsKey = false
        lastEncoded = stamp
        if !givesAtOnce { VTCompressionSessionCompleteFrames(session, untilPresentationTimeStamp: stamp) }
    }

    private func encoded(_ status: OSStatus, _ sample: CMSampleBuffer?, _ time: CMTime, _ ticket: Int) {
        // One from before the screen turned has the old size, and says nothing about the encoder used now.
        guard lock.withLock({ pending.done(ticket) }) else { return }
        guard status == noErr else { return failed() }
        // Without a sample the encoder left the picture out by itself.
        guard let sample, let frame = autoreleasepool(invoking: { AnnexB.frame(from: sample) }) else { return }
        lock.withLock { failures = 0 }
        onFrame(Frame(data: frame.data, key: frame.key, captured: time))
    }

    private func failed() {
        let many = lock.withLock {
            failures += 1
            return failures == Self.maxFailures
        }
        if many { onFailure() }
    }

    private func makeSession() -> VTCompressionSession? {
        guard let size else { return nil }
        var made: VTCompressionSession?
        guard VTCompressionSessionCreate(allocator: kCFAllocatorDefault, width: Int32(size.width), height: Int32(size.height), codecType: kCMVideoCodecType_H264,
                                         encoderSpecification: nil, imageBufferAttributes: nil, compressedDataAllocator: nil, outputCallback: nil,
                                         refcon: nil, compressionSessionOut: &made) == noErr, let made else {
            failed()
            return nil
        }
        VTSessionSetProperty(made, key: kVTCompressionPropertyKey_RealTime, value: kCFBooleanTrue)
        VTSessionSetProperty(made, key: kVTCompressionPropertyKey_ProfileLevel, value: kVTProfileLevel_H264_Main_AutoLevel)
        VTSessionSetProperty(made, key: kVTCompressionPropertyKey_AllowFrameReordering, value: kCFBooleanFalse)
        // Otherwise it may hold a few pictures back, and with no more than two of them out it would never get the next.
        givesAtOnce = VTSessionSetProperty(made, key: kVTCompressionPropertyKey_MaxFrameDelayCount, value: 0 as CFNumber) == noErr
        VTSessionSetProperty(made, key: kVTCompressionPropertyKey_ExpectedFrameRate, value: Self.framesPerSecond as CFNumber)
        // Key frames when the viewer needs one, not by the clock.
        VTSessionSetProperty(made, key: kVTCompressionPropertyKey_MaxKeyFrameInterval, value: 3_600 as CFNumber)
        VTSessionSetProperty(made, key: kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality, value: kCFBooleanTrue)
        applyBitrate(made)
        VTCompressionSessionPrepareToEncodeFrames(made)
        session = made
        return made
    }

    private func applyBitrate(_ session: VTCompressionSession) {
        VTSessionSetProperty(session, key: kVTCompressionPropertyKey_AverageBitRate, value: bitrate as CFNumber)
        // Bytes in any one second: a burst may be half as much again as the average.
        VTSessionSetProperty(session, key: kVTCompressionPropertyKey_DataRateLimits, value: [bitrate * 3 / 16, 1] as CFArray)
    }

    /// A few small hardware buffers of one size. With all of them in use the picture is left out, rather than use more memory.
    private final class Pool {
        let size: ShareSize.Size
        private var pool: CVPixelBufferPool?

        init(size: ShareSize.Size) {
            self.size = size
            let buffers: [CFString: Any] = [
                kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
                kCVPixelBufferWidthKey: size.width,
                kCVPixelBufferHeightKey: size.height,
                kCVPixelBufferIOSurfacePropertiesKey: [:] as [String: Any],
            ]
            CVPixelBufferPoolCreate(kCFAllocatorDefault, [kCVPixelBufferPoolMinimumBufferCountKey: 2] as CFDictionary, buffers as CFDictionary, &pool)
        }

        func buffer() -> CVPixelBuffer? {
            guard let pool else { return nil }
            var made: CVPixelBuffer?
            CVPixelBufferPoolCreatePixelBufferWithAuxAttributes(kCFAllocatorDefault, pool, [kCVPixelBufferPoolAllocationThresholdKey: 5] as CFDictionary, &made)
            return made
        }
    }
}
