import Foundation
import Network
import XCTest
@testable import BridgeyMac

/// A monotonic clock the tests move by hand.
final class FakeClock {
    private(set) var now: TimeInterval = 1_000
    func read() -> TimeInterval { now }
    func advance(_ seconds: TimeInterval) { now += seconds }
    func set(_ value: TimeInterval) { now = value }
}

/// Pairing security round 3 (docs/security-review-0.10.md, second re-review): one test per attack.
final class PairingRound3Tests: XCTestCase {
    private func dialler(committed: Bool, hasKey: Bool = true) -> PairingPosition {
        PairingPosition(initiatedLocally: true, committed: committed, holdsRemoteCommitment: false, hasSessionKey: hasKey)
    }

    private func dialled(holdsCommitment: Bool, hasKey: Bool = true) -> PairingPosition {
        PairingPosition(initiatedLocally: false, committed: false, holdsRemoteCommitment: holdsCommitment, hasSessionKey: hasKey)
    }

    // MARK: 1. Trusted IDs and committed pairings

    /// Attack: one end forgot the other; a man in the middle starts a committed pairing under the trusted ID, hoping the
    /// end that still trusts it confirms without showing a code.
    func testACommittedPairingFromATrustedIDPromptsOnBothEnds() {
        XCTAssertFalse(PairingRules.autoConfirms(trusted: true, dialler(committed: true)))
        XCTAssertFalse(PairingRules.autoConfirms(trusted: true, dialled(holdsCommitment: true)))
        XCTAssertTrue(PairingRules.mayPromptUntrusted(dialler(committed: true)))
        XCTAssertTrue(PairingRules.mayPromptUntrusted(dialled(holdsCommitment: true)))
        // Only a plain reconnect skips the code.
        XCTAssertTrue(PairingRules.autoConfirms(trusted: true, dialler(committed: false)))
        XCTAssertTrue(PairingRules.autoConfirms(trusted: true, dialled(holdsCommitment: false)))
        XCTAssertFalse(PairingRules.autoConfirms(trusted: false, dialler(committed: false)))
        XCTAssertFalse(PairingRules.autoConfirms(trusted: false, dialled(holdsCommitment: false)))
    }

    /// Attack: cycle codes through committed offers under a trusted ID, which used to cost nothing.
    func testCommittedOffersFromTrustedIDsUseUpPairingAttempts() {
        XCTAssertTrue(PairingRules.chargesInboundAttempt(initiatedLocally: false, trusted: true, committedOffer: true))
        XCTAssertTrue(PairingRules.chargesInboundAttempt(initiatedLocally: false, trusted: false, committedOffer: true))
        XCTAssertFalse(PairingRules.chargesInboundAttempt(initiatedLocally: false, trusted: true, committedOffer: false))
        XCTAssertFalse(PairingRules.chargesInboundAttempt(initiatedLocally: true, trusted: true, committedOffer: true))
        XCTAssertEqual(PairingRules.inboundOffer(trusted: true, committed: true, remoteProtocol: 2, armed: true),
                       .answer(chargesLimiter: true))
    }

    // MARK: 2. Arming

    /// Attack: a device on the network sends committed offers while nobody is pairing, to put codes in front of a user
    /// who did not ask for them. Refused before the answer, and it costs no slot.
    func testACommittedOfferWhileNotArmedIsRefusedBeforeAnswering() {
        XCTAssertEqual(PairingRules.inboundOffer(trusted: false, committed: true, remoteProtocol: 2, armed: false), .refuse(.notArmed))
        XCTAssertEqual(PairingRules.inboundOffer(trusted: true, committed: true, remoteProtocol: 2, armed: false), .refuse(.notArmed))
        XCTAssertEqual(PairingRules.inboundOffer(trusted: false, committed: true, remoteProtocol: 2, armed: true), .answer(chargesLimiter: true))
        // A plain reconnect never needs arming.
        XCTAssertEqual(PairingRules.inboundOffer(trusted: true, committed: false, remoteProtocol: 2, armed: false), .answer(chargesLimiter: false))
        XCTAssertEqual(PairingRules.inboundOffer(trusted: true, committed: false, remoteProtocol: 1, armed: false), .answer(chargesLimiter: false))
    }

    /// Seen live (2026-11-01): the Work Mac and the Personal Mac each started pairing with the other, refused each
    /// other's offer as not_armed every 3 s for two minutes, and both failed with notAllowed. Mutual intent counts as
    /// armed for that one device only, and the lower device ID's dial is the one that goes on.
    func testCrossedPairingHasOneWinnerAndOnlyForTheDeviceBeingPaired() {
        let work = "09cdc5a3-0000-4000-8000-000000000000"
        let personal = "586c4581-0000-4000-8000-000000000000"
        let workAt = CrossedPairingTarget(deviceID: work, addresses: ["192.168.29.148"])
        let personalAt = CrossedPairingTarget(deviceID: personal, addresses: ["rb1.local.", "192.168.29.194"])
        func crossed(_ local: String, _ remote: String, from source: String?, _ target: CrossedPairingTarget?,
                     pending: Bool = true, committed: Bool = true) -> CrossedPairing {
            PairingRules.crossedPairing(localDeviceID: local, remoteDeviceID: remote, sourceAddress: source, target: target,
                                        ownPending: pending, committedOffer: committed)
        }
        // The higher ID answers the lower one's committed offer, even with pairing not armed...
        XCTAssertEqual(crossed(personal, work, from: "192.168.29.148", workAt), .answer)
        // ...and the lower ID keeps its own dial (the other side answers it).
        XCTAssertEqual(crossed(work, personal, from: "192.168.29.194", personalAt), .keepOwn)
        // IDs compare without case; an IPv4-mapped source is the same address.
        XCTAssertEqual(crossed(personal.uppercased(), work.uppercased(), from: "::ffff:192.168.29.148", workAt), .answer)
        // Only the device this end is pairing with: any other device still needs Allow pairing.
        let stranger = "00000000-0000-4000-8000-000000000001"
        XCTAssertEqual(crossed(personal, stranger, from: "192.168.29.148", workAt), .none)
        // Not pairing any more, an uncommitted (reconnect) offer, or an offer under this end's own ID: the usual rules.
        XCTAssertEqual(crossed(personal, work, from: "192.168.29.148", nil), .none)
        XCTAssertEqual(crossed(personal, work, from: "192.168.29.148", workAt, pending: false), .none)
        XCTAssertEqual(crossed(personal, work, from: "192.168.29.148", workAt, committed: false), .none)
        XCTAssertEqual(crossed(personal, personal, from: "192.168.29.194", personalAt), .none)
    }

    /// Security review of 0.10.0-rr.1-beta.19: the device ID in an offer is only a claim. A LAN device claiming the
    /// tapped device's ID (or a lower one) from another address gets the usual rules, so it can neither end the user's
    /// own dial nor take over the pairing.
    func testACrossedOfferMustComeFromTheTappedDevicesAddress() {
        let work = "09cdc5a3-0000-4000-8000-000000000000"
        let personal = "586c4581-0000-4000-8000-000000000000"
        let lowest = "00000000-0000-4000-8000-000000000000"
        var target = CrossedPairingTarget(deviceID: work, addresses: ["Work-Mac.local.", "192.168.29.148", "fd07::1"])
        // The user's dial to Work-Mac.local. reached this address.
        target.note(address: "fd07:0:0:0:a617:db5e:ab7:e9f1")
        func crossed(_ remote: String, from source: String?) -> CrossedPairing {
            PairingRules.crossedPairing(localDeviceID: personal, remoteDeviceID: remote, sourceAddress: source, target: target,
                                        ownPending: true, committedOffer: true)
        }
        // The spoofer at 192.168.29.50: under the tapped ID, a lower ID, or with no source address (link-local).
        XCTAssertEqual(crossed(work, from: "192.168.29.50"), .none)
        XCTAssertEqual(crossed(lowest, from: "192.168.29.50"), .none)
        XCTAssertEqual(crossed(lowest, from: "192.168.29.148"), .none, "a lower ID is not the tapped device")
        XCTAssertEqual(crossed(work, from: nil), .none)
        // The tapped device itself, from a discovered address or the one the dial reached.
        XCTAssertEqual(crossed(work, from: "192.168.29.148"), .answer)
        XCTAssertEqual(crossed(work, from: "fd07:0:0:0:a617:db5e:ab7:e9f1"), .answer)
        XCTAssertFalse(target.admits(remoteDeviceID: work, sourceAddress: "192.168.29.50"))
    }

    /// Security review: a spoofed-ID offer arrives while the user's own pairing waits for Allow pairing on the tapped
    /// device, with Allow pairing on here too (setup's pair step holds it). It is answered like any armed offer, but it
    /// does not set the user's pairing aside (so the code step refuses it as busy and the own pairing goes on); only
    /// the tapped device at one of its addresses does. The spoofed one leaves an `unverified_source` diagnostic.
    func testASpoofedOfferDuringTheAllowWaitLeavesTheUsersPairingInPlace() {
        let work = "09cdc5a3-0000-4000-8000-000000000000"
        let personal = "586c4581-0000-4000-8000-000000000000"
        let target = CrossedPairingTarget(deviceID: work, addresses: ["Work-Mac.local.", "192.168.29.148"])
        func yields(_ remote: String, from source: String?, pending: Bool = true, committed: Bool = true) -> Bool {
            PairingRules.yieldsOwnPairing(ownPending: pending, committedOffer: committed, target: target,
                                          remoteDeviceID: remote, sourceAddress: source)
        }
        // Armed here, so the offer itself is answered...
        XCTAssertEqual(PairingRules.inboundOffer(trusted: false, committed: true, remoteProtocol: 2, armed: true), .answer(chargesLimiter: true))
        // ...but the tapped ID from another address does not park the user's pairing.
        XCTAssertFalse(yields(work, from: "192.168.29.50"))
        XCTAssertFalse(yields(work.uppercased(), from: nil))
        XCTAssertEqual(PairingRules.crossedPairing(localDeviceID: personal, remoteDeviceID: work, sourceAddress: "192.168.29.50",
                                                   target: target, ownPending: true, committedOffer: true), .none)
        XCTAssertEqual(target.unverifiedSourceDetail(remoteDeviceID: work, sourceAddress: "192.168.29.50"), "src_v4.50_known_name.v4.148")
        XCTAssertEqual(target.unverifiedSourceDetail(remoteDeviceID: work, sourceAddress: nil), "src_none_known_name.v4.148")
        // The tapped device itself does, and leaves no unverified diagnostic; another ID or an uncommitted offer never.
        XCTAssertTrue(yields(work, from: "192.168.29.148"))
        XCTAssertNil(target.unverifiedSourceDetail(remoteDeviceID: work, sourceAddress: "::ffff:192.168.29.148"))
        XCTAssertNil(target.unverifiedSourceDetail(remoteDeviceID: personal, sourceAddress: "192.168.29.50"))
        XCTAssertFalse(yields(work, from: "192.168.29.148", committed: false))
        XCTAssertFalse(yields(work, from: "192.168.29.148", pending: false))
        XCTAssertFalse(PairingRules.yieldsOwnPairing(ownPending: true, committedOffer: true, target: nil,
                                                     remoteDeviceID: work, sourceAddress: "192.168.29.148"))
    }

    /// Security review: only one end knows the other's ID (the other found it by address). The lower end keeps its own
    /// dial once, then its dial meets not_armed from that device too: it falls back to the usual rules for it, so the
    /// "wants to pair" card shows and Allow pairing answers, instead of refusing for two minutes.
    func testTheLowerEndFallsBackWhenTheOtherEndDoesNotKnowItsID() {
        let work = "09cdc5a3-0000-4000-8000-000000000000"
        let personal = "586c4581-0000-4000-8000-000000000000"
        var target = CrossedPairingTarget(deviceID: personal, addresses: ["192.168.29.194"])
        func crossed() -> CrossedPairing {
            PairingRules.crossedPairing(localDeviceID: work, remoteDeviceID: personal, sourceAddress: "192.168.29.194", target: target,
                                        ownPending: true, committedOffer: true)
        }
        // not_armed before any crossed offer is the ordinary wait for Allow pairing.
        XCTAssertFalse(target.ownDialNotArmed())
        XCTAssertEqual(crossed(), .keepOwn)
        target.keepOwnDial()
        XCTAssertTrue(target.ownDialNotArmed(), "kept its own dial, yet the other end is not armed for it")
        XCTAssertFalse(target.ownDialNotArmed(), "falls back once")
        XCTAssertEqual(crossed(), .none)
        // The usual rules for that offer: refused (with the card) until Allow pairing, then answered.
        XCTAssertEqual(PairingRules.inboundOffer(trusted: false, committed: true, remoteProtocol: 2, armed: false), .refuse(.notArmed))
        XCTAssertEqual(PairingRules.inboundOffer(trusted: false, committed: true, remoteProtocol: 2, armed: true), .answer(chargesLimiter: true))
        XCTAssertTrue(target.admits(remoteDeviceID: personal, sourceAddress: "192.168.29.194"), "and answering it sets the own dial aside")
    }

    func testAllowPairingArmsForTwoMinutesOnMonotonicTime() {
        let clock = FakeClock()
        var arming = PairingArming(now: clock.read)
        XCTAssertFalse(arming.isArmed)
        arming.arm()
        XCTAssertEqual(arming.remainingSeconds, 120)
        clock.advance(119.5)
        XCTAssertTrue(arming.isArmed)
        XCTAssertEqual(arming.remainingSeconds, 1)
        clock.advance(0.5)
        XCTAssertFalse(arming.isArmed)
        XCTAssertEqual(arming.remainingSeconds, 0)
        // Each tap starts the two minutes again.
        arming.arm()
        clock.advance(100)
        arming.arm()
        clock.advance(100)
        XCTAssertTrue(arming.isArmed)
        XCTAssertEqual(arming.remainingSeconds, 20)
        arming.disarm()
        XCTAssertFalse(arming.isArmed)
        // An open pairing screen holds it on, with no countdown, until it closes.
        arming.hold(true)
        clock.advance(10_000)
        XCTAssertTrue(arming.isArmed)
        XCTAssertEqual(arming.remainingSeconds, 0)
        arming.hold(false)
        XCTAssertFalse(arming.isArmed)
    }

    /// Attack: keep a pairing screen armed (or catch every Allow pairing) and cycle codes all day: three a minute, and
    /// never more than ten an hour.
    func testOffersCannotCycleCodesFasterThanTenAnHour() {
        let clock = FakeClock()
        var limiter = InboundPairingLimiter(now: clock.read)
        var answered = 0
        for _ in 0..<60 {
            for _ in 0..<5 where limiter.tryAcquire() { answered += 1 }
            clock.advance(60)
        }
        XCTAssertEqual(answered, 10)
        // An hour after the first ones, slots come back.
        clock.set(1_000 + InboundPairingLimiter.hour)
        XCTAssertTrue(limiter.tryAcquire())
    }

    /// Attack: move the Mac's wall clock back or forward so old attempts fall out of the window. The limiter and the
    /// arming read only the monotonic clock.
    func testTheLimiterRunsOnMonotonicTimeNotTheWallClock() {
        let uptime = ProcessInfo.processInfo.systemUptime
        XCTAssertEqual(systemUptimeClock(), uptime, accuracy: 1)
        let clock = FakeClock()
        var limiter = InboundPairingLimiter(limit: 3, window: 60, now: clock.read)
        for _ in 0..<3 { XCTAssertTrue(limiter.tryAcquire()) }
        // Whatever Date says, the same monotonic instant stays limited.
        XCTAssertFalse(limiter.tryAcquire())
        clock.advance(59.9)
        XCTAssertFalse(limiter.tryAcquire())
        clock.advance(0.1)
        XCTAssertTrue(limiter.tryAcquire())
    }

    // MARK: 3. Prompt tokens

    /// Attack (race): a second pairing replaces the prompt just as the user taps Codes match for the first; the tap
    /// must not confirm the code the user never saw.
    func testACodesMatchTapForAnEarlierPromptDoesNotConfirmANewOne() {
        XCTAssertTrue(PairingRules.promptMatches(sessionToken: "a1", requested: "a1"))
        XCTAssertFalse(PairingRules.promptMatches(sessionToken: "b2", requested: "a1"))
        XCTAssertFalse(PairingRules.promptMatches(sessionToken: nil, requested: "a1"))
        XCTAssertFalse(PairingRules.promptMatches(sessionToken: "a1", requested: ""))
        XCTAssertFalse(PairingRules.promptMatches(sessionToken: nil, requested: ""))
    }

    // MARK: 5. Pairing frames after authentication, tagged cancel

    /// Attack: inject pairing frames into an authenticated session (a second offer, confirm or reveal), or end it with a
    /// forged cancel.
    func testPairingFramesAfterAuthenticationAreDroppedExceptATaggedCancel() {
        for kind in ["pairing.offer", "pairing.answer", "pairing.reveal", "pairing.confirm"] {
            XCTAssertFalse(PairingRules.admitsPairingFrame(kind: kind, authenticated: true, hasEnvelopeKey: true, tagged: true, tagValid: true), kind)
            XCTAssertFalse(PairingRules.admitsPairingFrame(kind: kind, authenticated: true, hasEnvelopeKey: false, tagged: false, tagValid: false), kind)
        }
        XCTAssertTrue(PairingRules.admitsPairingFrame(kind: "pairing.cancel", authenticated: true, hasEnvelopeKey: true, tagged: true, tagValid: true))
        XCTAssertFalse(PairingRules.admitsPairingFrame(kind: "pairing.cancel", authenticated: true, hasEnvelopeKey: true, tagged: false, tagValid: false))
        XCTAssertFalse(PairingRules.admitsPairingFrame(kind: "pairing.cancel", authenticated: true, hasEnvelopeKey: true, tagged: true, tagValid: false))
        // A protocol 1 session has no tags at all.
        XCTAssertTrue(PairingRules.admitsPairingFrame(kind: "pairing.cancel", authenticated: true, hasEnvelopeKey: false, tagged: false, tagValid: false))
    }

    /// Attack: during the code check, send a cancel with a forged tag (for example a reason that blames the other end).
    func testAForgedTaggedCancelBeforeAuthenticationIsDropped() {
        XCTAssertFalse(PairingRules.admitsPairingFrame(kind: "pairing.cancel", authenticated: false, hasEnvelopeKey: true, tagged: true, tagValid: false))
        XCTAssertTrue(PairingRules.admitsPairingFrame(kind: "pairing.cancel", authenticated: false, hasEnvelopeKey: true, tagged: true, tagValid: true))
        // Untagged cancels are taken (the other end may not have the key yet), and so are tags this end cannot check.
        XCTAssertTrue(PairingRules.admitsPairingFrame(kind: "pairing.cancel", authenticated: false, hasEnvelopeKey: true, tagged: false, tagValid: false))
        XCTAssertTrue(PairingRules.admitsPairingFrame(kind: "pairing.cancel", authenticated: false, hasEnvelopeKey: false, tagged: true, tagValid: false))
        for kind in ["pairing.offer", "pairing.answer", "pairing.reveal", "pairing.confirm"] {
            XCTAssertTrue(PairingRules.admitsPairingFrame(kind: kind, authenticated: false, hasEnvelopeKey: false, tagged: false, tagValid: false), kind)
        }
        // The tag covers the reason: a relabelled reason no longer verifies.
        let key = SessionSecurity.envelopeKey(sessionKey: Data(repeating: 7, count: 32))
        var cancel = PairingMessage(kind: "pairing.cancel", sessionId: "s1", reason: PairingCancelReason.timeout.rawValue)
        cancel.tag = SessionSecurity.tag(envelopeKey: key, senderDeviceID: "phone", message: cancel)
        XCTAssertTrue(SessionSecurity.tagMatches(envelopeKey: key, senderDeviceID: "phone", message: cancel))
        cancel.reason = PairingCancelReason.mismatch.rawValue
        XCTAssertFalse(SessionSecurity.tagMatches(envelopeKey: key, senderDeviceID: "phone", message: cancel))
    }

    // MARK: 6. Uncommitted offers from untrusted devices

    /// Attack: relay an uncommitted (0.9-style) offer to get answered and charged, or to grind the code on the other leg.
    func testAnUntrustedOfferWithoutCommitmentIsRefusedBeforeItCostsAnAttempt() {
        for armed in [false, true] {
            XCTAssertEqual(PairingRules.inboundOffer(trusted: false, committed: false, remoteProtocol: 1, armed: armed), .refuse(.needsProtocol2))
            XCTAssertEqual(PairingRules.inboundOffer(trusted: false, committed: false, remoteProtocol: 2, armed: armed), .refuse(.notTrusted))
        }
    }

    // MARK: Reasons and timeouts

    func testCancelReasonsMapToWhatEachEndShows() {
        XCTAssertEqual(PairingCancelReason(wire: "mismatch"), .mismatch)
        XCTAssertEqual(PairingCancelReason(wire: "not_armed"), .notArmed)
        XCTAssertEqual(PairingCancelReason(wire: "needs_protocol_2"), .needsProtocol2)
        XCTAssertEqual(PairingCancelReason(wire: "something_new"), .cancelled)
        XCTAssertEqual(PairingCancelReason(wire: nil), .cancelled)
        func received(_ reason: PairingCancelReason, local: Bool = false, remote: Bool = false) -> PairingFailure? {
            PairingRules.failure(forCancel: reason, localConfirmed: local, remoteConfirmed: remote)
        }
        XCTAssertEqual(received(.mismatch), .mismatchRemote)
        XCTAssertEqual(received(.cancelled), .cancelledRemote)
        XCTAssertEqual(received(.busy), .busy)
        XCTAssertEqual(received(.rateLimited), .rateLimited)
        XCTAssertNil(received(.notArmed))
        XCTAssertEqual(received(.timeout, local: true), .timeoutRemote)
        XCTAssertEqual(received(.timeout, remote: true), .timeoutLocal)
        XCTAssertEqual(received(.timeout), .timeoutNeither)
        XCTAssertEqual(received(.timeout, local: true, remote: true), .timeoutNeither)
        XCTAssertEqual(PairingRules.timeoutFailure(localConfirmed: true, remoteConfirmed: false), .timeoutRemote)
        XCTAssertEqual(PairingRules.timeoutFailure(localConfirmed: false, remoteConfirmed: true), .timeoutLocal)
        XCTAssertEqual(PairingRules.timeoutFailure(localConfirmed: false, remoteConfirmed: false), .timeoutNeither)
    }

    func testEveryFailureNamesTheDeviceWithoutDashes() {
        let named: Set<PairingFailure> = [.cancelledRemote, .connectionLost, .busy, .mismatchRemote, .mismatchLocal, .timeoutRemote,
                                         .oldVersion, .noAnswer, .notAllowed, .rateLimited, .identityChanged, .inviteUnreached, .alreadyPaired, .guestNetwork]
        for failure in PairingFailure.allCases {
            let message = failure.message(peerName: "Galaxy S24")
            XCTAssertFalse(message.isEmpty, failure.rawValue)
            XCTAssertFalse(message.contains("\u{2014}") || message.contains("\u{2013}"), failure.rawValue)
            XCTAssertEqual(message.contains("Galaxy S24"), named.contains(failure), failure.rawValue)
        }
        XCTAssertEqual(PairingFailure.mismatchRemote.message(peerName: "Galaxy S24"),
                       "Galaxy S24 said the codes don\u{2019}t match. Nothing was paired. Try again and check both screens show the same code.")
        XCTAssertEqual(PairingFailure.timeoutLocal.message(peerName: "Galaxy S24"), "Codes match was not tapped here in time.")
    }

    func testThePairingCodeIsGroupedAndReadDigitByDigit() {
        XCTAssertEqual(formattedPairingCode("482913"), "482 913")
        XCTAssertEqual(formattedPairingCode("482 913"), "482 913")
        XCTAssertEqual(formattedPairingCode("12345"), "12345")
        XCTAssertEqual(pairingCodeSpokenLabel("482913"), "4 8 2 9 1 3")
        XCTAssertEqual(pairingCodeSpokenLabel("482 913"), "4 8 2 9 1 3")
        XCTAssertEqual(pairingCountdownText(118), "1:58")
        XCTAssertEqual(pairingCountdownText(5), "0:05")
        XCTAssertEqual(pairingCountdownText(-3), "0:00")
    }
}

/// Fixes from the review of the merged 0.10 branch.
final class PairingRound4Tests: XCTestCase {
    /// Attack: forget a phone, then answer the Mac's still-scheduled background reconnect and hope it becomes a pairing.
    func testABackgroundReconnectNeverCommitsAndStopsOnceForgotten() {
        XCTAssertFalse(PairingRules.diallerCommits(userStarted: false, targetTrusted: true))
        XCTAssertFalse(PairingRules.diallerCommits(userStarted: false, targetTrusted: false))
        XCTAssertTrue(PairingRules.diallerCommits(userStarted: true, targetTrusted: false))
        XCTAssertFalse(PairingRules.backgroundDialAllowed(targetTrusted: false))
        XCTAssertTrue(PairingRules.backgroundDialAllowed(targetTrusted: true))
        let uncommitted = PairingPosition(initiatedLocally: true, committed: false, holdsRemoteCommitment: false, hasSessionKey: true)
        XCTAssertFalse(PairingRules.mayPromptUntrusted(uncommitted))
    }

    /// Allow pairing does not outlast sleep: it ends on the sleep notice, and its clock counts sleep anyway.
    func testAllowPairingEndsWhenTheMacSleeps() {
        var now: TimeInterval = 1_000
        var arming = PairingArming(now: { now })
        arming.arm()
        now += 30
        XCTAssertTrue(arming.isArmed)
        arming.systemWillSleep()
        XCTAssertFalse(arming.isArmed)
        XCTAssertEqual(arming.remainingSeconds, 0)
        // An open pairing screen still holds it on.
        arming.hold(true)
        arming.systemWillSleep()
        XCTAssertTrue(arming.isArmed)
    }

    func testTheArmingClockCountsSleep() {
        // CLOCK_MONOTONIC on macOS keeps counting while asleep; systemUptime does not.
        let reference = TimeInterval(clock_gettime_nsec_np(CLOCK_MONOTONIC)) / 1_000_000_000
        XCTAssertEqual(continuousClock(), reference, accuracy: 1)
        // systemUptime uses a different clock domain. Absolute readings need not share an
        // origin/rate; the public sleep-counting clock above is the relevant reference.
    }
}

/// Found by the live probe of a throwaway Mac build: a refusal's pairing.cancel was cancelled with its connection
/// before it went out, so the phone never learned why (older Bridgey, not allowed, busy, codes did not match).
final class PairingLastWordTests: XCTestCase {
    func testTheLastMessageArrivesBeforeTheConnectionCloses() throws {
        let listener = try NWListener(using: .tcp, on: .any)
        let received = expectation(description: "the cancel arrives, then the connection ends")
        let buffer = ReceivedBytes()
        listener.newConnectionHandler = { connection in
            connection.start(queue: .main)
            func read() {
                connection.receive(minimumIncompleteLength: 1, maximumLength: 65_536) { data, _, complete, error in
                    if let data { buffer.append(data) }
                    if complete || error != nil {
                        received.fulfill()
                    } else {
                        read()
                    }
                }
            }
            read()
        }
        let ready = expectation(description: "listening")
        listener.stateUpdateHandler = { if case .ready = $0 { ready.fulfill() } }
        listener.start(queue: .main)
        wait(for: [ready], timeout: 5)
        let port = try XCTUnwrap(listener.port)
        let client = NWConnection(host: "127.0.0.1", port: port, using: .tcp)
        client.stateUpdateHandler = { state in
            if case .ready = state {
                sendFinalAndCancel(client, Data("{\"kind\":\"pairing.cancel\",\"sessionId\":\"s\",\"reason\":\"not_armed\"}\n".utf8))
            }
        }
        client.start(queue: .main)
        wait(for: [received], timeout: 5)
        XCTAssertEqual(String(decoding: buffer.data, as: UTF8.self), "{\"kind\":\"pairing.cancel\",\"sessionId\":\"s\",\"reason\":\"not_armed\"}\n")
        listener.cancel()
    }
}

private final class ReceivedBytes: @unchecked Sendable {
    private let lock = NSLock()
    private var bytes = Data()
    var data: Data { lock.withLock { bytes } }
    func append(_ more: Data) { lock.withLock { bytes.append(more) } }
}
