import UIKit

private func fixtureMeasure(
  _ bytes: UnsafePointer<UInt8>?, _ count: Int, _ size: Float, _ width: Float,
  _ out: UnsafeMutablePointer<ExactSceneMetrics>?
) {
  let label = UILabel()
  label.numberOfLines = 0
  label.font = UIFont.preferredFont(forTextStyle: .body).withSize(CGFloat(size))
  label.text = String(decoding: UnsafeBufferPointer(start: bytes, count: count), as: UTF8.self)
  let measured = label.sizeThatFits(CGSize(width: CGFloat(width), height: .greatestFiniteMagnitude))
  let height = Float(measured.height)
  out?.pointee = ExactSceneMetrics(
    width: Float(ceil(measured.width)), height: height,
    baseline: clampBaseline(label.font.ascender, height: height))
}
func timingFixture(_ fixture:[String:Any], in parent:SessionView, completion:@escaping([String:Any])->Void) {
    let view=SessionView(frame:parent.frame,holding:Snapshot()), expected=Snapshot()
    parent.superview?.addSubview(view)
    let bytes=try! Data(contentsOf:Bundle.main.url(forResource:"hello",withExtension:"plan")!)
#if CAPTURED_SHOWN
    let session=bytes.withUnsafeBytes {createAppSession($0.bindMemory(to:UInt8.self).baseAddress,$0.count,1,Float(view.bounds.width),Float(view.bounds.height),17)!}
#else
    let session=bytes.withUnsafeBytes {exact_session_create($0.bindMemory(to:UInt8.self).baseAddress,$0.count,1,Float(view.bounds.width),Float(view.bounds.height),17,fixtureMeasure,appLinks())!}
#endif
  keepTurnRecords(session)
    let seedCoveredPress = argument("--applier-seed") == "covered-press-moves-url"
    var failures:[[String:Any]]=[], step=0, targets:[ExactSceneTarget]=[]
    func fail(_ diagnostic:String) {failures.append(["step":step,"observation":"timing","diagnostic":diagnostic])}
    func drive()->[String:Any] {
        let bytes=Array("{\"inspect\":true}".utf8)
        let text=bytes.withUnsafeBufferPointer {b in stringBytes {exact_session_drive(session,b.baseAddress,b.count,$0)}}
        return try! JSONSerialization.jsonObject(with:Data(text.utf8)) as! [String:Any]
    }
    func apply() throws {
        guard let raw=exact_session_take(session) else {throw NSError(domain:"timing expected a published revision",code:1)}
        let revision=Revision(raw);try expected.apply(revision);try view.apply(revision)
    }
    func acknowledge() {
        let h=expected.header;var ack=ExactSceneAcknowledgement(session:h.session,revision:h.revision,generation:h.generation)
        if !exact_session_acknowledge(session,&ack) {fail("timing acknowledgement refused")}
    }
    func finish() {
        completion(["name":fixture["name"]!,"failures":failures,"elapsedMs":0,"presses":targets.map {["node":$0.node,"revision":$0.revision,"generation":$0.generation]}])
        view.dispose();view.removeFromSuperview();exact_session_free(session)
    }
    do {
        try apply();acknowledge()
        // The bundle carries no replies when the plan fetches over URLSession; the case carries its own.
        guard let replies=fixture["replies"] else {throw NSError(domain:"timing case needs its replies; generate them from fixtures.toml",code:1)}
        let data=try JSONSerialization.data(withJSONObject:replies)
        if !data.withUnsafeBytes({exact_session_fixtures(session,$0.bindMemory(to:UInt8.self).baseAddress,$0.count)}) {fail("timing fixture carrier refused")}
        try apply()
#if CAPTURED_SHOWN
        guard let raw = exact_session_shown_identity(session) else { throw NSError(domain: "timing needs the shown identity", code: 1) }
        let authority = ShownAuthority(raw)
#endif
        view.pressSink={target in
            targets.append(target);var t=target
#if CAPTURED_SHOWN
            var queued = false
            if !exact_session_press(session, &t, authority.raw, &queued) || !queued || !exact_session_run(session) { fail("timing press refused at the boundary") }
#else
            if !exact_session_press(session,&t) || !exact_session_run(session) {fail("timing press refused at the boundary")}
#endif
            if seedCoveredPress && targets.count == 2 {
                let url = Array("/notes/1".utf8)
                if !url.withUnsafeBufferPointer({ exact_session_open(session, $0.baseAddress, $0.count) }) {
                    fail("timing seed could not open /notes/1")
                }
            }
        }
    } catch {fail(String(describing:error));finish();return}
    _ = PresentedFrame(view) { error in
        step=1;if let error=error {fail(error)}
        let held=expected.header.revision
        for n in 0..<(fixture["timing"] as! Int) {
            if !exact_session_resize(session,Float(280+n*20),600,17) {fail("timing intervening update refused")}
            if let raw=exact_session_take(session) { _=Revision(raw);fail("timing published while presentation acknowledgement was withheld") }
        }
        do {
            let id=expected.nodes.last(where: {$0.flags & SceneFlag.pressable != 0})!.node
            guard let control=view.views[id] as? UIControl else {throw NSError(domain:"timing row has no control",code:1)}
            let before = drive()["turns"] as! [[String:Any]]
            try pointPress(control,in:view.window!)
            let first = drive()
            let turns = first["turns"] as! [[String:Any]]
            let events = turns.dropFirst(before.count).filter { ($0["cause"] as? [String:Any])?["Event"] != nil }
            if events.count != 1 || events.first?["verdict"] as? String != "Accepted" || first["url"] as? String != "/notes/2" {
                fail("timing first press did not record one accepted event and open /notes/2")
            }
            try pointPress(control,in:view.window!)
            if targets.count != 2 || targets.contains(where:{$0.revision != held || $0.node != id || $0.generation != expected.node(id)!.generation}) {fail("timing presses do not name the still-presented incarnation")}
            let second = drive()
            let after = second["turns"] as! [[String:Any]]
            let url = second["url"] as? String
            if url != first["url"] as? String { fail("timing covered press changed the URL to \(url ?? "<missing>")") }
            if !NSArray(array: after).isEqual(to: turns) {
                fail("timing covered press changed the journal (\(turns.count) to \(after.count) turns)")
            }
            if let raw=exact_session_take(session) { _=Revision(raw);fail("timing published while presentation acknowledgement was withheld") }
            acknowledge();try apply()
        } catch {fail(String(describing:error))}
        comparePresentation(view,expected:expected) {checks in
            step=2;for check in checks {fail(check)};finish()
        }
    }
}
