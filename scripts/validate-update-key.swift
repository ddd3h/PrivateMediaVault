import CryptoKit
import Foundation

// generate_keys from Sparkle 2.10 exports a base64-encoded 32-byte Ed25519 seed.
// Check the pair before publishing a build that would reject all future updates.
let env = ProcessInfo.processInfo.environment
guard let secret = env["SPARKLE_PRIVATE_KEY"],
      let seed = Data(base64Encoded: secret.trimmingCharacters(in: .whitespacesAndNewlines)),
      seed.count == 32,
      let key = try? Curve25519.Signing.PrivateKey(rawRepresentation: seed),
      let publicKey = env["SPARKLE_PUBLIC_ED_KEY"],
      key.publicKey.rawRepresentation.base64EncodedString() == publicKey.trimmingCharacters(in: .whitespacesAndNewlines)
else {
    fputs("Sparkle signing keys are missing, invalid, or do not match. See docs/releases.md.\n", stderr)
    exit(1)
}
