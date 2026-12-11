import XCTest
import Vision

final class ReaderTests: XCTestCase {
    private func capture(_ name: String, _ app: XCUIApplication) {
        let image = XCTAttachment(screenshot: app.screenshot())
        image.name = name
        image.lifetime = .keepAlways
        add(image)
    }

    // GPUI renders document text into a Metal surface. Check what the user sees.
    private func location(of text: String, in app: XCUIApplication) throws -> XCUICoordinate? {
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        try VNImageRequestHandler(cgImage: app.screenshot().image.cgImage!).perform([request])
        guard let line = request.results?.first(where: {
            $0.topCandidates(1).first?.string.localizedCaseInsensitiveContains(text) == true
        }) else { return nil }
        return app.coordinate(withNormalizedOffset: CGVector(dx: line.boundingBox.midX, dy: 1 - line.boundingBox.midY))
    }

    private func openFixture(_ ext: String, in app: XCUIApplication) throws {
        let url = try XCTUnwrap(Bundle(for: Self.self).url(forResource: "Reading", withExtension: ext))
        app.open(url)
        let back = app.buttons["reader-home"]
        XCTAssertTrue(back.waitForExistence(timeout: 15))
        XCTAssertEqual(app.navigationBars.firstMatch.value as? String, "Reading." + ext)
        XCTAssertFalse(app.navigationBars.staticTexts["Reading." + ext].exists)
        // Real recents survive launches. Put this fixture at its first heading
        // before tests that exercise its body or compare folded content.
        let first = app.cells.containing(.staticText, identifier: "Field Notes").firstMatch
        if !first.exists { app.navigationBars.buttons["Contents"].tap() }
        first.tap()
    }

    func testPickerCancellationKeepsDocument() throws {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        try openFixture("org", in: app)
        app.buttons["reader-home"].tap()
        capture("Recent documents", app)
        app.buttons["Browse Files"].tap()
        let sheet = app.otherElements["document-picker"].firstMatch
        XCTAssertTrue(sheet.waitForExistence(timeout: 15))
        // Files owns the contents of this remote view. Inspect the full display
        // for its dismissal control, including the icon-only version.
        let closeLabels = ["cancel", "close", "x", "×", "✕"]
        var close: XCUICoordinate?
        let presented = NSPredicate { _, _ in
            let request = VNRecognizeTextRequest()
            let screen = XCUIScreen.main.screenshot()
            guard let image = screen.image.cgImage else { return false }
            try? VNImageRequestHandler(cgImage: image).perform([request])
            guard let box = request.results?.first(where: { line in
                line.boundingBox.midY > 0.7 && closeLabels.contains(line.topCandidates(1).first?.string.lowercased() ?? "")
            })?.boundingBox else { return false }
            close = app.coordinate(withNormalizedOffset: CGVector(dx: box.midX, dy: 1 - box.midY))
            return true
        }
        let outcome = XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: presented, object: nil)], timeout: 20)
        if outcome != .completed {
            let screenshot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
            screenshot.name = "System document picker"
            screenshot.lifetime = .keepAlways
            add(screenshot)
        }
        try XCTUnwrap(close).tap()
        app.cells["reader-continue"].tap()
        let returned = NSPredicate { _, _ in (try? self.location(of: "Field Notes", in: app)) != nil }
        XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: returned, object: nil)], timeout: 10), .completed)
    }

    func testContinueReadingSurvivesRelaunchInDarkMode() throws {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        func selectTheme(_ theme: String) {
            app.buttons["More"].tap()
            app.buttons["Reading Appearance"].tap()
            app.segmentedControls.buttons[theme].tap()
            app.buttons["appearance-close"].tap()
        }
        func backgroundBrightness() throws -> UInt8 {
            let screen = try XCTUnwrap(XCUIScreen.main.screenshot().image.cgImage)
            let edge = CGRect(x: 2, y: screen.height / 2, width: 1, height: 1)
            let pixel = try XCTUnwrap(screen.cropping(to: edge))
            let context = try XCTUnwrap(CGContext(data: nil, width: 1, height: 1, bitsPerComponent: 8,
                                                  bytesPerRow: 1, space: CGColorSpaceCreateDeviceGray(), bitmapInfo: 0))
            context.draw(pixel, in: CGRect(x: 0, y: 0, width: 1, height: 1))
            return try XCTUnwrap(context.data).load(as: UInt8.self)
        }

        try openFixture("md", in: app)
        try openFixture("org", in: app)
        let chapter = app.cells.containing(.staticText, identifier: "Observations").firstMatch
        if !chapter.exists { app.navigationBars.buttons["Contents"].tap() }
        chapter.tap()
        selectTheme("Dark")
        app.buttons["reader-home"].tap()
        app.terminate()
        app.launch()

        let card = app.cells["reader-continue"]
        XCTAssertTrue(card.waitForExistence(timeout: 10))
        XCTAssertEqual(card.label, "Reading.org")
        XCTAssertEqual(card.value as? String, "Observations")
        XCTAssertTrue(app.cells.containing(.staticText, identifier: "Reading.md").firstMatch.exists)
        XCTAssertNotNil(try location(of: "Return to Last Position", in: app))
        XCTAssertLessThan(try backgroundBrightness(), 64)
        capture("Dark document library", app)
        card.tap()
        XCTAssertNotNil(try location(of: "Observation 1.", in: app))
        XCTAssertNil(try location(of: "Visible detail", in: app))

        selectTheme("Light")
        app.buttons["reader-home"].tap()
        XCTAssertNotNil(try location(of: "Return to Last Position", in: app))
        XCTAssertGreaterThan(try backgroundBrightness(), 192)
        capture("Light document library", app)
        card.tap()
        selectTheme("System")
    }

    func testOverviewRestoresDocumentAndAppearanceStaysOpen() throws {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages", "(en)"]
        try openFixture("org", in: app)
        try openFixture("md", in: app)
        // XCTest opens each external URL in a fresh process. Reopen the first
        // document from Recents to put both panels into the same live session.
        app.buttons["reader-home"].tap()
        app.cells.containing(.staticText, identifier: "Reading.org").firstMatch.tap()
        app.buttons["More"].tap()
        app.buttons["Document Overview"].tap()
        let card = app.buttons["Reading.md"].firstMatch
        XCTAssertTrue(card.waitForExistence(timeout: 5))
        capture("Open documents", app)
        card.tap()
        XCTAssertTrue(app.buttons["reader-home"].waitForExistence(timeout: 5))
        XCTAssertEqual(app.navigationBars.firstMatch.value as? String, "Reading.md")
        app.buttons["More"].tap()
        app.buttons["Reading Appearance"].tap()
        let lines = app.switches["Line Numbers"]
        XCTAssertTrue(lines.waitForExistence(timeout: 5))
        capture("Reading appearance", app)
        let old = lines.value as? String
        lines.tap()
        XCTAssertNotEqual(old, lines.value as? String)
        lines.tap()
        app.buttons["appearance-close"].tap()
        // Pinch over the ordinary paragraphs following the table and source block.
        let paragraphs = app.cells.containing(.staticText, identifier: "Observations").firstMatch
        if !paragraphs.exists { app.navigationBars.buttons["Contents"].tap() }
        paragraphs.tap()
        if paragraphs.exists { app.navigationBars.buttons["Contents"].tap() }
        app.pinch(withScale: 0.88, velocity: -0.8)
        XCTAssertTrue(app.buttons["reader-home"].isHittable)
        XCTAssertFalse(app.buttons["Reading.org"].firstMatch.exists)
        app.pinch(withScale: 0.42, velocity: -1.1)
        XCTAssertTrue(app.buttons["Reading.org"].waitForExistence(timeout: 5))
        app.buttons["Reading.org"].tap()
        XCTAssertEqual(app.navigationBars.firstMatch.value as? String, "Reading.org")
    }

    func testFindCancelRestoresReadingAndOutlineJumpsToHeading() throws {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages", "(en)"]
        try openFixture("org", in: app)
        app.buttons["More"].tap()
        app.buttons["Find in Document"].tap()
        let search = app.searchFields.firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 5))
        search.tap()
        search.typeText("Observation 42")
        XCTAssertTrue(app.staticTexts["1/1"].waitForExistence(timeout: 5))
        capture("Document search", app)
        app.buttons["Cancel"].firstMatch.tap()
        XCTAssertNotNil(try location(of: "Visible detail", in: app))
        let chapter = app.cells.containing(.staticText, identifier: "Observations").firstMatch
        if !chapter.exists { app.navigationBars.buttons["Contents"].tap() }
        capture("Contents", app)
        chapter.tap()
        XCTAssertNotNil(try location(of: "Observation 1.", in: app))
        XCTAssertNil(try location(of: "Visible detail", in: app))
        XCTAssertFalse(app.buttons["Back to Previous Location"].exists)
    }

    func testReaderOnlyActivatesAvailableLinks() throws {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages", "(en)"]
        try openFixture("org", in: app)
        try XCTUnwrap(location(of: "Unavailable appendix", in: app)).doubleTap()
        XCTAssertFalse(app.alerts.firstMatch.exists)
        XCTAssertNotNil(try location(of: "Visible detail", in: app))

        try XCTUnwrap(location(of: "Read observations", in: app)).doubleTap()
        XCTAssertNotNil(try location(of: "Observation 1.", in: app))
    }

    func testReaderAdaptsToRotation() throws {
        let app = XCUIApplication()
        continueAfterFailure = false
        try openFixture("org", in: app)
        defer { XCUIDevice.shared.orientation = .portrait }
        XCUIDevice.shared.orientation = .landscapeLeft
        XCTAssertTrue(app.buttons["reader-home"].waitForExistence(timeout: 5))
        XCTAssertEqual(app.navigationBars.firstMatch.value as? String, "Reading.org")
        if UIDevice.current.userInterfaceIdiom == .pad {
            XCTAssertTrue(app.segmentedControls.buttons["Contents"].exists)
        }
        capture("Landscape reader", app)
    }

    // Opt in with TEST_RUNNER_ORG_STUDIO_SCROLL_TEST=1. For frame timings select
    // screenshots in the test plan: screen recording changes ProMotion's cadence.
    @MainActor
    func testScrollCurrentDocument() throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["ORG_STUDIO_SCROLL_TEST"] == "1")
        continueAfterFailure = false
        let app = XCUIApplication(bundleIdentifier: "org.orgstudio.reader")
        app.activate()
        let back = app.buttons["reader-home"]
        if !back.exists {
            let recent = app.cells.firstMatch
            try XCTSkipUnless(recent.waitForExistence(timeout: 5), "Requires a recent document")
            recent.tap()
        }
        XCTAssertTrue(back.waitForExistence(timeout: 15))

        func bodyPixels() throws -> Data {
            let image = try XCTUnwrap(app.screenshot().image.cgImage)
            let body = CGRect(x: image.width / 8, y: image.height / 4,
                              width: image.width * 3 / 4, height: image.height / 2)
            let crop = try XCTUnwrap(image.cropping(to: body))
            return try XCTUnwrap(UIImage(cgImage: crop).pngData())
        }

        let initial = try bodyPixels()
        let top = app.coordinate(withNormalizedOffset: CGVector(dx: 0.52, dy: 0.22))
        let bottom = app.coordinate(withNormalizedOffset: CGVector(dx: 0.52, dy: 0.84))
        var moved = false
        for index in 0..<4 {
            let upward = index.isMultiple(of: 2)
            let (start, end) = upward ? (bottom, top) : (top, bottom)
            XCTContext.runActivity(named: upward ? "Drag up" : "Drag down") { _ in
                start.press(forDuration: 0.05, thenDragTo: end,
                            withVelocity: XCUIGestureVelocity(170), thenHoldForDuration: 0.2)
            }
            if !moved { moved = try bodyPixels() != initial }
        }
        XCTAssertTrue(moved, "Expected the document body to move during a drag")

        // Start the next stroke while the previous one is still decelerating.
        // Keep screenshots and accessibility queries outside this sequence.
        let left = app.coordinate(withNormalizedOffset: CGVector(dx: 0.75, dy: 0.42))
        let right = app.coordinate(withNormalizedOffset: CGVector(dx: 0.84, dy: 0.68))
        XCTContext.runActivity(named: "Repeated diagonal flicks and direction changes") { _ in
            for upward in [true, true, false, false, true, false] {
                let (start, end) = upward ? (right, left) : (left, right)
                start.press(forDuration: 0.04, thenDragTo: end,
                            withVelocity: XCUIGestureVelocity(950), thenHoldForDuration: 0)
            }
        }
    }

    func testVerticalDragCanStartOnTableAndCode() throws {
        let app = XCUIApplication()
        continueAfterFailure = false
        for label in ["River", "count + 4"] {
            try openFixture("org", in: app)
            let start = try XCTUnwrap(location(of: label, in: app))
            let heading = try XCTUnwrap(location(of: "Field Notes", in: app))
            let end = start.withOffset(CGVector(dx: 12, dy: -100))
            start.press(forDuration: 0.05, thenDragTo: end,
                        withVelocity: XCUIGestureVelocity(600), thenHoldForDuration: 0.2)
            if let after = try location(of: "Field Notes", in: app) {
                XCTAssertLessThan(after.screenPoint.y, heading.screenPoint.y - 50)
            } else {
                XCTAssertNotNil(try location(of: "Observations", in: app))
            }
        }
    }

    func testDocumentOpeningFoldingAndScrolling() throws {
        let app = XCUIApplication()
        continueAfterFailure = false
        for ext in ["org", "md"] {
            try openFixture(ext, in: app)
            XCTAssertNotNil(try location(of: "River", in: app))
            XCTAssertNotNil(try location(of: "count + 4", in: app))
            capture("Code block " + ext, app)
            XCTAssertNotNil(try location(of: "Visible detail", in: app))
            try XCTUnwrap(location(of: "Field Notes", in: app)).tap()
            XCTAssertNil(try location(of: "Visible detail", in: app))
            try XCTUnwrap(location(of: "Field Notes", in: app)).tap()
            XCTAssertNotNil(try location(of: "Visible detail", in: app))
            app.swipeUp()
            XCTAssertNil(try location(of: "Visible detail", in: app))
            capture("Scrolled document " + ext, app)
        }
    }
}
