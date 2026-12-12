import UIKit
final class NavigationChecks {
    weak var host:SessionView?
    var stage=0,ticks=0,comparisons=0,failures:[String]=[],finished=false
    var geometry: [[String: Any]] = []
    var geometryComparisons = 0
    weak var originalEntry: UIViewController?
    weak var retiredScroll: UIScrollView?
    var expandedBarHeight: CGFloat = 0
    var replyDeadline: CFTimeInterval = 0
    var firstLateScrollFrame: (revision: UInt64, containsLoadingLabel: Bool, loadingVisible: Bool, routeChildren: Int?)?
    var visitsBeforeSelectingOther: Set<UInt64>?
    var reselectScroll: Bool?
  var uncovered = false
    let start = CACurrentMediaTime()
    init(_ host:SessionView){self.host=host;DispatchQueue.main.async{self.next()}}
    func check(_ ok:Bool,_ name:String){comparisons += 1;if !ok{failures.append("stage \(stage) \(name)")}}
    func button(_ name:String)->UIControl? {host?.views.values.compactMap{$0 as? UIControl}.first(where:{$0.accessibilityLabel==name})}
    func press(_ name:String){guard let c=button(name),let w=host?.window else{check(false,"control \(name)");return};let r=c.convert(c.bounds,to:w);check(w.hitTest(CGPoint(x:r.midX,y:r.midY),with:nil) === c,"hittable \(name)");c.sendActions(for:.touchUpInside)}
    func readScrollGeometry() {
        guard let host, let window = host.window, let nav = host.navigation.values.first,
              let scroll = nav.topViewController?.contentScrollView(for: .top) else {
            failures.append("stage \(stage) scroll geometry unavailable")
            return
        }
        func expect(_ matches: Bool, _ name: String) {
            geometryComparisons += 1
            if !matches { failures.append("stage \(stage) \(name)") }
        }
        func rect(_ frame: CGRect) -> [CGFloat] {
            [frame.minX, frame.minY, frame.width, frame.height]
        }
        let inset = scroll.adjustedContentInset
        let safeArea = scroll.safeAreaInsets
    // The route's first child is its header: a bar that shows it replaces it, and a route
    // that says it has no bar keeps it on the page, as the web paints it.
    let route = host.snapshot?.entries.first(where: {
      host.controllers[$0.visit] === nav.topViewController
    })
    let header = route.flatMap { host.snapshot?.children($0.node).first }.flatMap { host.views[$0] }
    let top = header.map { $0.convert($0.bounds, to: window) }
        if stage == 1 { expect(inset.top == 116, "automatic inset of 116 points") }
    if stage == 3 && uncovered {
      // The window is uncovered with no bar: the scroll returns to the platform's insets
      // where the document left it, its content still at its origin.
      expect(
        !host.viewportCover && scroll.contentInsetAdjustmentBehavior == .automatic
          && scroll.contentOffset.y == -scroll.adjustedContentInset.top,
        "uncovered scroll returns to automatic insets at its origin")
    } else if stage == 3 {
            expect(host.viewportCover && nav.isNavigationBarHidden, "covered viewport with hidden bar")
            expect(scroll.contentInsetAdjustmentBehavior == .never, "covered scroll disables adjustment")
    } else if stage == 4 {
      // The bar is back over an uncovered window: the scroll's content starts under it.
      expect(
        scroll.contentInsetAdjustmentBehavior == .automatic
          && Float(scroll.contentOffset.y) == Float(-scroll.adjustedContentInset.top),
        "restored scroll starts at its origin under the bar")
        }
        var row: [String: Any] = [
            "stage": stage,
            "cover": host.viewportCover,
            "policy": scroll.contentInsetAdjustmentBehavior.rawValue,
            "insets": [inset.top, inset.left, inset.bottom, inset.right],
            "safeArea": [safeArea.top, safeArea.left, safeArea.bottom, safeArea.right],
            "offset": [scroll.contentOffset.x, scroll.contentOffset.y],
            "scroll": rect(scroll.convert(scroll.bounds, to: window)),
            "bar": rect(nav.navigationBar.convert(nav.navigationBar.bounds, to: window)),
        ]
    if let header, let top { row["header"] = ["frame": rect(top), "hidden": header.isHidden] }
    #if DEVELOPMENT
      row["originWrites"] = host.operationWork["scroll-origin-writes", default: 0]
    #endif
        let names = stage == 4 || stage == 6 ? ["Details", "External"] : ["Toggle cover", "Change chrome"]
        for name in names {
            guard let control = button(name) else {
                failures.append("stage \(stage) geometry for \(name)")
                continue
            }
            let frame = control.convert(control.bounds, to: window)
            let hit = window.hitTest(CGPoint(x: frame.midX, y: frame.midY), with: nil)
            if stage == 1 || stage == 2 { expect(hit === control, "scroll geometry hit \(name)") }
            row[name] = [
                "frame": rect(frame),
                "hit": hit.map { String(describing: type(of: $0)) } ?? "nil",
                "hitsControl": hit === control,
            ]
        }
        geometry.append(row)
    }
    func url()->String {guard let s=host?.session else{return ""};return stringBytes {exact_session_url(s,$0)}}
    func compare(_ mode:Int,_ covered:Bool) {
        guard let h=host,let nav=h.navigation.values.first,let c=nav.topViewController,let owner=h.superview else{check(false,"navigation controller");return}
        let reference=UIViewController();reference.title=mode==2 ? "" : "Home";reference.navigationItem.largeTitleDisplayMode = mode==2 ? .never : .always
        let scroll=UIScrollView();reference.view.addSubview(scroll);reference.setContentScrollView(scroll,for:.top)
    // With no bar the page holds its header. The reference lays that page out by UIKit
    // alone: the fixture's "Home" in the platform's first title size, bold, from the top of
    // a covered window, and the scroll after it, moved by no inset.
    let heading = UILabel()
    if mode == 2 {
      heading.text = "Home"
      heading.font = .systemFont(
        ofSize: UIFontDescriptor.preferredFontDescriptor(
          withTextStyle: .title1,
          compatibleWith: UITraitCollection(preferredContentSizeCategory: .large)
        ).pointSize, weight: .bold)
      reference.view.addSubview(heading)
      scroll.contentInsetAdjustmentBehavior = .never
      heading.translatesAutoresizingMaskIntoConstraints = false
      scroll.translatesAutoresizingMaskIntoConstraints = false
      let page = reference.view!
      NSLayoutConstraint.activate([
        heading.topAnchor.constraint(equalTo: page.topAnchor),
        heading.leadingAnchor.constraint(equalTo: page.leadingAnchor),
        heading.trailingAnchor.constraint(equalTo: page.trailingAnchor),
        scroll.topAnchor.constraint(equalTo: heading.bottomAnchor),
        scroll.leadingAnchor.constraint(equalTo: page.leadingAnchor),
        scroll.trailingAnchor.constraint(equalTo: page.trailingAnchor),
        scroll.bottomAnchor.constraint(equalTo: page.bottomAnchor),
      ])
    }
        let expected=UINavigationController(rootViewController:reference);expected.navigationBar.prefersLargeTitles=mode != 2;expected.setNavigationBarHidden(mode==2,animated:false)
        if mode==1{let clear=UINavigationBarAppearance();clear.configureWithTransparentBackground();reference.navigationItem.scrollEdgeAppearance=clear}
        let window=UIWindow(windowScene:h.window!.windowScene!);window.rootViewController=expected;window.windowLevel = .init(-1);window.isHidden=false;window.layoutIfNeeded();defer{window.isHidden=true}
        check(nav.isNavigationBarHidden==expected.isNavigationBarHidden,"bar presence")
        check(nav.navigationBar.prefersLargeTitles==expected.navigationBar.prefersLargeTitles,"large title preference")
        check(c.navigationItem.largeTitleDisplayMode==reference.navigationItem.largeTitleDisplayMode,"large title mode")
        check(c.title==reference.title,"native title")
        let actualScroll=c.contentScrollView(for:.top)
        check(actualScroll != nil && h.views.values.contains(where:{$0 === actualScroll}),"authored navigationScroll")
        check((c.navigationItem.scrollEdgeAppearance != nil)==(reference.navigationItem.scrollEdgeAppearance != nil),"scroll edge appearance")
        let wanted=covered ? owner.bounds : owner.safeAreaLayoutGuide.layoutFrame
        check(h.frame==wanted,"viewport frame \(h.frame) expected \(wanted)")
    if mode == 2 {
      // Both sides are read in their windows' coordinates: the header's frame, and where
      // the scroll's content starts. The scene's geometry is single precision, and the two
      // sides are held equal at that precision.
      let wanted = heading.convert(heading.bounds, to: window)
      let start = scroll.convert(CGPoint.zero, to: window)
      let route = h.snapshot?.entries.first(where: { h.controllers[$0.visit] === c })
      let header = route.flatMap { h.snapshot?.children($0.node).first }.flatMap { h.views[$0] }
      let frame = header.map { $0.convert($0.bounds, to: h.window) }
      let origin = actualScroll.map { $0.convert(CGPoint.zero, to: h.window) }
      func rect(_ frame: CGRect?) -> [CGFloat] {
        frame.map { [$0.minX, $0.minY, $0.width, $0.height] } ?? []
      }
      func point(_ point: CGPoint?) -> [CGFloat] { point.map { [$0.x, $0.y] } ?? [] }
      func same(_ read: [CGFloat], _ wanted: [CGFloat]) -> Bool {
        read.map { Float($0) } == wanted.map { Float($0) }
      }
      check(
        header?.isHidden == false && same(rect(frame), rect(wanted)),
        "page header frame \(rect(frame)) expected \(rect(wanted))")
      check(
        same(point(origin), point(start)),
        "scroll content origin \(point(origin)) expected \(point(start))")
      geometry.append([
        "stage": stage,
        "reference": ["header": rect(wanted), "origin": point(start)],
        "product": ["header": rect(frame), "origin": point(origin)],
      ])
    }
    // Two stacks with different insets. The viewport is that of the first in the scene's
    // order: a second stack at a node after the outlet leaves the viewport. A scene whose
    // first outlet has the greater id is a fixture of the applier's rulings.
    if let outlet = h.viewportOutlet, let later = h.snapshot?.all.last, later != outlet,
      h.navigation[later] == nil
    {
      let viewport = h.contentRect
      let other = UINavigationController(rootViewController: UIViewController())
      other.additionalSafeAreaInsets = UIEdgeInsets(top: 40, left: 0, bottom: 0, right: 0)
      h.navigation[later] = other
      check(
        h.viewportOutlet == outlet && h.contentRect == viewport,
        "the viewport is the first outlet's in the scene's order")
      h.navigation[later] = nil
      // Number 0 is below every node's here and the scene shows no node of that number. A
      // stack held at it is not the first outlet, though its number is the least.
      h.navigation[0] = other
      check(
        h.snapshot?.place(0) == nil && h.viewportOutlet == outlet && h.contentRect == viewport,
        "the viewport is an outlet's that the scene shows, not the least number's")
      h.navigation[0] = nil
    }
        if covered {check(h.contentRect==h.bounds,"cover includes safe area")}
    }
    func next(){
        guard let h=host,!finished else{return}
        if let failure=h.failure{check(false,"native refusal: \(failure.text)");finish();return}
        if h.snapshot==nil || h.acknowledgement != nil || h.barsMoving(){ticks += 1;if ticks>140{check(false,"did not settle: \(h.failure?.text ?? "no failure")");finish();return};DispatchQueue.main.asyncAfter(deadline:.now()+0.05){self.next()};return}
        ticks=0
        #if FORM_CONTROLS
        if argument("--form-controls") != nil {
            guard let toggle = button("Enabled") as? UISwitch,
                  let slider = button("Level") as? UISlider else {
                check(false, "missing native controls")
                finish()
                return
            }
            switch stage {
            case 0:
                check(!toggle.isOn && !slider.isEnabled, "initial state")
                check(slider.minimumValue == 1 && slider.maximumValue == 10 && slider.value == 2, "bounds and value")
                toggle.isOn = true
                toggle.sendActions(for: .valueChanged)
            case 1:
                check(toggle.isOn && slider.isEnabled, "typed switch change")
                slider.value = 6.7
                slider.sendActions(for: .valueChanged)
            case 2:
                check(slider.value == 6.5, "snapped thumb")
                check(h.views.values.contains { ($0 as? UILabel)?.text == "Values 6.5 and 6.5" }, "input and change")
                let scrolls = h.views.values.compactMap { $0 as? UIScrollView }
                guard let pulled = scrolls.first(where: { $0.refreshControl != nil }),
                      let pull = pulled.refreshControl else {
                    check(false, "missing refresh control")
                    finish()
                    return
                }
                check(!pull.isRefreshing, "initial refresh state")
                check(
                    h.navigation.values.contains { pull.isDescendant(of: $0.navigationBar) },
                    "refresh control hosted in the navigation bar")
                // Show the control and start it as a pull does: its spinner, which never ends,
                // spins only while the control shows
                pulled.contentOffset.y = -pulled.adjustedContentInset.top - pull.bounds.height
                pull.beginRefreshing()
                pull.sendActions(for: .valueChanged)
            case 3:
                check(h.views.values.contains { ($0 as? UILabel)?.text == "Reloading" }, "refresh handler")
                check(h.views.values.contains { ($0 as? UIScrollView)?.refreshControl?.isRefreshing == true }, "refresh state")
                toggle.isOn = false
                toggle.sendActions(for: .valueChanged)
            default:
                check(h.views.values.contains { ($0 as? UILabel)?.text == "Idle" }, "completed refresh")
                check(h.views.values.contains { ($0 as? UIScrollView)?.refreshControl?.isRefreshing == false }, "spinner stopped")
                finish()
                return
            }
            stage += 1
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { self.next() }
            return
        }
        #endif
        if argument("--automatic-route-insets") != nil {
            automaticRouteInsets(h)
            return
        }
        if argument("--scroll-inset-work") != nil {
            insetWork(h)
            return
        }
        if argument("--scroll-inset-limit") != nil {
            insetLimit(h)
            return
        }
        if argument("--empty-navigation-scroll") != nil {
            emptyFirstScroll(h)
            return
        }
        if argument("--late-navigation-scroll") != nil {
            lateScroll(h)
            return
        }
        if argument("--retained-navigation-scroll") != nil {
            retainedScroll(h)
            return
        }
        if stage <= 4 || stage == 6 { readScrollGeometry() }
        switch stage {
        case 0:compare(0,false);press("Change chrome")
        case 1:compare(1,false);press("Toggle cover")
        case 2:compare(1,true);press("Change chrome")
    case 3:
      // One sequence restores the bar and uncovers the window in one turn; the other
      // uncovers the window first and reads it with no bar.
      if uncovered || argument("--navigation-reset") == "direct" {
        if !uncovered { compare(2, true) }
        press("Reset")
        break
      }
      compare(2, true)
      press("Toggle cover")
      uncovered = true
      DispatchQueue.main.asyncAfter(deadline: .now() + 0.25) { self.next() }
      return
        case 4:compare(0,false);press("Details")
        case 5:
            check(url()=="/detail","href route URL \(url())")
            if let nav=h.navigation.values.first{check(nav.viewControllers.count==2,"derived stack");check(nav.topViewController?.title=="Detail","detail title");nav.popViewController(animated:false)}
        case 6:check(url()=="/","Back route URL");compare(0,false);stage += 1;press("External");DispatchQueue.main.asyncAfter(deadline:.now()+3){if !self.finished{self.check(false,"external URL completion");self.finish()}};return
        default:finish();return
        }
        stage += 1;DispatchQueue.main.asyncAfter(deadline:.now()+0.25){self.next()}
    }
    private func automaticRouteInsets(_ host: SessionView) {
        guard let window = host.window, let session = host.session,
              let route = host.navigation.values.first?.topViewController,
              let scroll = route.contentScrollView(for: .top),
              let marker = button("Change chrome"),
              let owner = window.rootViewController else {
            check(false, "missing automatic route inset fixture")
            finish()
            return
        }
        window.layoutIfNeeded()
        if stage > 0 {
            var row: [String: Any] = [
                "automatic": scroll.contentInsetAdjustmentBehavior == .automatic,
                "cover": host.viewportCover,
                "native": scroll.adjustedContentInset.top,
                "reported": host.viewportInsets.top,
                "marker": marker.convert(marker.bounds, to: scroll).minY,
                "layouts": exact_session_viewport_layout_pass(session),
                "revision": host.snapshot?.header.revision ?? 0,
            ]
            #if DEVELOPMENT
            row["ordered"] = host.revisionWork["ordered", default: []].count
            #endif
            geometry.append(row)
        }
        switch stage {
        case 0: press("Toggle cover")
        case 1: route.additionalSafeAreaInsets.top += 11
        case 2: owner.additionalSafeAreaInsets.top += 13
        case 3: press("Pad safe area")
        case 4: owner.additionalSafeAreaInsets.top += 17
        default: finish(); return
        }
        stage += 1
        window.layoutIfNeeded()
        DispatchQueue.main.async { self.next() }
    }
    private func insetLimit(_ host: SessionView) {
        if stage >= 2 {
            guard let window = host.window, let nav = host.navigation.values.first,
                  let scroll = nav.topViewController?.contentScrollView(for: .top),
                  let marker = button("Change chrome") else {
                check(false, "padding check needs window, route scroll and marker")
                finish()
                return
            }
            geometry.append([
                "cover": host.viewportCover,
                "barVisible": !nav.isNavigationBarHidden,
                "automatic": scroll.contentInsetAdjustmentBehavior == .automatic,
                "nativeInset": scroll.adjustedContentInset.top,
                "scrollSafeArea": scroll.safeAreaInsets.top,
                "reportedInset": host.viewportInsets.top,
                "marker": marker.convert(marker.bounds, to: scroll).minY,
                "presentedMarker": marker.convert(marker.bounds, to: window).minY,
            ])
        }
        let actions = ["Change chrome", "Toggle cover", "Pad safe area"]
        guard stage < actions.count else { finish(); return }
        press(actions[stage])
        stage += 1
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.25) { self.next() }
    }
    private func insetWorkReading(_ host: SessionView) -> [String: Any] {
        let scrolls = host.views.values.compactMap { $0 as? UIScrollView }.sorted { $0.tag < $1.tag }
        var row: [String: Any] = [
            "milliseconds": (CACurrentMediaTime() - start) * 1_000,
            "revision": host.snapshot?.header.revision ?? 0,
            "refusal": host.failure?.text ?? "",
            "scrolls": scrolls.map { scroll in
                [
                    "node": scroll.tag,
                    "name": scroll.accessibilityLabel ?? "",
                    "policy": scroll.contentInsetAdjustmentBehavior.rawValue,
                ] as [String: Any]
            },
        ]
#if DEVELOPMENT
        row["writes"] = host.operationWork["scroll-inset-writes", default: 0]
        row["originWrites"] = host.operationWork["scroll-origin-writes", default: 0]
        row["aborts"] = host.refusedChanges
#endif
        return row
    }
    private func insetWork(_ host: SessionView) {
        guard let window = host.window else {
            check(false, "inset work needs a window")
            finish()
            return
        }
        geometry.append(insetWorkReading(host))
        let actions = ["Chrome", "Fit", "Chrome", "Fit", "Unrelated", "Fit",
                       "Add", "Chrome", "Add", "Fit", "Both", "Both"]
        guard stage < actions.count else {
            host.open("/absent")
            geometry.append(insetWorkReading(host))
            finish()
            return
        }
        guard let control = button(actions[stage]) else {
            check(false, "missing \(actions[stage])")
            finish()
            return
        }
        let frame = control.convert(control.bounds, to: window)
        guard window.hitTest(CGPoint(x: frame.midX, y: frame.midY), with: nil) === control else {
            check(false, "covered \(actions[stage])")
            finish()
            return
        }
#if DEVELOPMENT
        if stage == actions.count - 1, argument("--scroll-inset-abort") != nil {
            host.seedOverride = "wrong-base"
        }
#endif
        control.sendActions(for: .touchUpInside)
        stage += 1
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.25) { self.next() }
    }
    func externalCompleted(_ url:String,_ opened:Bool){check(url=="https://example.com" && opened,"system opens external href");finish()}
    func finish() {
        guard !finished else { return }
        finished = true
        let path = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("navigation.json")
        var report: [String: Any] = [
            "comparisons": comparisons,
            "geometryComparisons": geometryComparisons,
            "failures": failures,
            "geometry": geometry,
        ]
        if let frame = firstLateScrollFrame {
            report["firstFrame"] = [
                "revision": frame.revision,
                "containsLoadingLabel": frame.containsLoadingLabel,
                "loadingVisible": frame.loadingVisible,
                "routeChildren": frame.routeChildren as Any,
            ]
        }
        try! JSONSerialization.data(withJSONObject: report).write(to: path, options: .atomic)
    }
}
