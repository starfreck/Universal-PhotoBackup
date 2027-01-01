import Foundation
import Vision

guard CommandLine.arguments.count > 1 else { exit(0) }
let url = URL(fileURLWithPath: CommandLine.arguments[1])

let request = VNRecognizeTextRequest()
request.recognitionLevel = .fast
request.usesLanguageCorrection = false

let handler = VNImageRequestHandler(url: url, options: [:])
try? handler.perform([request])

let lines = (request.results ?? []).compactMap { $0.topCandidates(1).first?.string }
if !lines.isEmpty {
    print(lines.joined(separator: "\n"))
}
