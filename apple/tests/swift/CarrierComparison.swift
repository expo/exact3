import Foundation
import Dispatch

func text(_ get: (UnsafeMutablePointer<Int>) -> UnsafePointer<UInt8>?) -> String {
    var count=0; guard let p=get(&count) else { return "" }; return String(decoding:UnsafeBufferPointer(start:p,count:count),as:UTF8.self)
}
func measure(_ p: UnsafePointer<UInt8>?, _ count: Int, _ size: Float, _ width: Float, _ out: UnsafeMutablePointer<ExactSceneMetrics>?) {
    out?.pointee=ExactSceneMetrics(width:min(Float(count)*size,width),height:size,baseline:size)
}
struct BootRefusal: Error, CustomStringConvertible {
    let description: String
}
func session(_ bytes: Data, requests: Bool) throws -> UnsafeMutableRawPointer {
    let links = exact_links_create()!
    exact_links_router(links)
    if requests { exact_links_requests(links) }
    guard let session = bytes.withUnsafeBytes({
        exact_session_create($0.bindMemory(to: UInt8.self).baseAddress, $0.count, 1, 390, 844, 17, measure, links)
    }) else {
        throw BootRefusal(description: "no session handle; recreate it with a valid plan")
    }
    let refusal = text { exact_session_error(session, $0) }
    if !refusal.isEmpty {
        exact_session_free(session)
        throw BootRefusal(description: refusal)
    }
  // The comparison reads each side's whole turn history.
  exact_session_keep_turns(session)
    return session
}
func drive(_ s: UnsafeMutableRawPointer,_ step: [String:Any]) -> [String:Any] {
    let bytes=try! JSONSerialization.data(withJSONObject:step)
    let value=bytes.withUnsafeBytes {b in text {exact_session_drive(s,b.bindMemory(to:UInt8.self).baseAddress,b.count,$0)}}
    return try! JSONSerialization.jsonObject(with:Data(value.utf8)) as! [String:Any]
}
func reply(_ row: [String: Any]) {
    let bytes = try! JSONSerialization.data(withJSONObject: row, options: [.sortedKeys])
    print(String(decoding: bytes, as: UTF8.self))
    fflush(stdout)
}
@main struct Comparison {
    static func main() {
        let args = CommandLine.arguments
        let seed = args[1]
        let test: Compare
        do {
            test = try Compare(seed, args[2], plan: args[3])
        } catch {
            reply(["refusal": "carrier.boot: \(error)"])
            exit(1)
        }
        reply(["ready": true])
        if seed == "twice-boot-reply" { reply(["ready": true]) }
        DispatchQueue.global().async {
            while let line=readLine() {
                let command=try! JSONSerialization.jsonObject(with:Data(line.utf8)) as! [String:Any]
                let done=DispatchSemaphore(value:0)
                DispatchQueue.main.async {test.step(command) {row in
                    reply(row)
                    done.signal()
                }}
                done.wait()
            }
            exit(0)
        }
        dispatchMain()
    }
}
final class Compare {
    let native: UnsafeMutableRawPointer
    let script: UnsafeMutableRawPointer
    let carrier: URLCarrier
    var scriptRequests: [UnsafeMutableRawPointer]=[]
    var released: [[String:Any]]=[], cancelled: [UInt64]=[], deliveries: [String]=[], answers:[String]=[]
    init(_ seed: String, _ origin: String, plan: String) throws {
        guard let bytes = try? Data(contentsOf: URL(fileURLWithPath: plan)) else {
            throw BootRefusal(description: "cannot read plan; supply a readable compiled plan")
        }
        let requests = seed != "no-request-link"
        let native = try session(bytes, requests: requests)
        do {
            script = try session(bytes, requests: requests)
        } catch {
            exact_session_free(native)
            throw error
        }
        self.native = native
        carrier=URLCarrier(session:native,queue:.main,changed:{})
        carrier.seed=seed;carrier.origin=origin
    }
    func scriptPump() {
        exact_carrier_poll(script,Unmanaged.passUnretained(self).toOpaque(),{ctx,request in
            let c=Unmanaged<Compare>.fromOpaque(ctx!).takeUnretainedValue();let r=request!
            c.scriptRequests.append(r)
            var n=0;let p=exact_carrier_request_debug(r,&n)!
            let value=try! JSONSerialization.jsonObject(with:Data(bytes:p,count:n)) as! [String:Any];exact_carrier_debug_free(UnsafeMutablePointer(mutating:p),n)
            c.released.append(value)
        },{ctx,ticket in Unmanaged<Compare>.fromOpaque(ctx!).takeUnretainedValue().cancelled.append(ticket)})
    }
    func inspect(_ s:UnsafeMutableRawPointer)->[String:Any] {
        if let revision=exact_session_take(s) {
            let h=exact_revision_header(revision)!.pointee
            var ack=ExactSceneAcknowledgement(session:h.session,revision:h.revision,generation:h.generation)
            _=exact_session_acknowledge(s,&ack);exact_revision_release(revision)
        }
        return try! JSONSerialization.jsonObject(with:Data(text{exact_carrier_state(s,$0)}.utf8)) as! [String:Any]
    }
    func step(_ command:[String:Any],_ done:@escaping ([String:Any])->Void) {
        if let url=command["open"] as? String { for s in [native,script] {let bytes=Data(url.utf8);_=bytes.withUnsafeBytes{exact_session_open(s,$0.bindMemory(to:UInt8.self).baseAddress,$0.count)}} }
        carrier.pump();scriptPump()
        let finish = { [self] in
            if let reply=command["reply"] as? [String:Any] {
                let index=(reply["to"] as? Int) ?? ((reply["last_pair"] as? Int).map {scriptRequests.count-2+$0}) ?? (scriptRequests.count-1)
                let answer:UnsafeMutableRawPointer
                if let failed=reply["failed"] as? String {answer=failed=="redirect" ? "redirect-admission".withCString{exact_carrier_failure($0,1)!} : "network".withCString{exact_carrier_failure($0,0)!}}
                else if reply["over"] as? Bool == true {answer="body-ceiling".withCString{exact_carrier_failure($0,1)!}}
                else {answer=exact_carrier_response(UInt16(reply["status"] as! Int))!;let data=Data((reply["body"] as! String).utf8);data.withUnsafeBytes{exact_carrier_body(answer,$0.bindMemory(to:UInt8.self).baseAddress,$0.count)}}
                answers.append(reply["over"] as? Bool == true ? "body-ceiling" : reply["failed"] as? String == "redirect" ? "redirect-admission" : reply["failed"] != nil ? "network" : "status-\(reply["status"]!)")
                deliveries.append(text {exact_carrier_deliver(script,scriptRequests[index],answer,$0)})
            }
            carrier.pump();scriptPump()
            var a=inspect(native), b=inspect(script)
            a["released"]=carrier.released;a["cancelled"]=carrier.cancelled;a["deliveries"]=carrier.deliveries;a["answers"]=carrier.answers
            b["released"]=released;b["cancelled"]=cancelled;b["deliveries"]=deliveries;b["answers"]=answers
            var violations=carrier.violations
            if command["unadmitted"] as? Bool == true { violations.append("redirect-admission: server received an unadmitted hop") }
            if let received=command["received"] as? [[String:Any]] {
                let observed=received.map { r -> [String:Any] in
                    let headers=r["headers"] as! [[String]]
                    let expectedHeaders=(released.first{$0["url"] as? String == r["url"] as? String}?["headers"] as? [[String]]) ?? []
                    if !expectedHeaders.allSatisfy({e in headers.contains{ $0[0] == e[0].lowercased() && $0[1] == e[1] }}) {violations.append("server headers differ")}
                    return ["method":r["method"]!,"url":r["url"]!,"body":r["body"]!]
                }
                let expected=released.map {["method":$0["method"]!,"url":$0["url"]!,"body":$0["body"]!]}
                let orderedReceived=observed.sorted {String(describing:$0["url"]!)<String(describing:$1["url"]!)};let orderedExpected=expected.sorted {String(describing:$0["url"]!)<String(describing:$1["url"]!)}
                if !NSDictionary(dictionary:["rows":orderedReceived]).isEqual(to:["rows":orderedExpected]) {violations.append("server requests differ")}
            }
            done(["native":a,"script":b,"violations":violations])
        }
        if command["await"] as? Bool == true {carrier.waitForDelivery(finish)}
        else {DispatchQueue.main.asyncAfter(deadline:.now()+0.05,execute:finish)}
    }
}
