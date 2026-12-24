// Apple Intelligence for hasty, in a program of its own: the framework is for
// Swift only, and needs a newer macOS than the rest of hasty. build.rs builds
// it on Macs with Apple Silicon.
//
//   apple-intelligence check    prints "available", or why it is not
//   apple-intelligence          {"instructions": ..., "text": ...} on stdin,
//                               the text the model makes of it on stdout

import Foundation
import FoundationModels

struct Request: Decodable {
    let instructions: String
    let text: String
}

func fail(_ why: String) -> Never {
    FileHandle.standardError.write(Data((why + "\n").utf8))
    exit(1)
}

func state() -> String {
    switch SystemLanguageModel.default.availability {
    case .available: return "available"
    case .unavailable(.appleIntelligenceNotEnabled): return "not_enabled"
    case .unavailable(.modelNotReady): return "not_ready"
    case .unavailable(.deviceNotEligible): return "not_eligible"
    case .unavailable: return "unavailable"
    }
}

/// The reply as a field of its own, so that nothing is said around it.
/// `@Generable` would write this schema, but only Xcode has that macro.
func structured(_ r: Request) async throws -> String {
    let field = DynamicGenerationSchema.Property(name: "text", description: "The processed text, and nothing else", schema: .init(type: String.self))
    let schema = try GenerationSchema(root: .init(name: "Result", properties: [field]), dependencies: [])
    let session = LanguageModelSession(instructions: r.instructions)
    return try await session.respond(to: r.text, schema: schema, options: .init(temperature: 0)).content.value(String.self, forProperty: "text")
}

/// Plain text may use the guardrails meant for working on someone's own words,
/// which a schema may not.
func plain(_ r: Request) async throws -> String {
    let model = SystemLanguageModel(guardrails: .permissiveContentTransformations)
    let session = LanguageModelSession(model: model, instructions: r.instructions)
    return try await session.respond(to: r.text, options: .init(temperature: 0)).content
}

@main struct Main {
    static func main() async {
        if CommandLine.arguments.dropFirst().first == "check" {
            return print(state())
        }
        guard state() == "available" else { fail(state()) }
        guard let r = try? JSONDecoder().decode(Request.self, from: FileHandle.standardInput.readDataToEndOfFile()) else { fail("bad request") }
        do {
            print(try await structured(r))
        } catch {
            do {
                print(try await plain(r))
            } catch {
                fail(error.localizedDescription)
            }
        }
    }
}
