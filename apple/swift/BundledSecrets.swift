import Foundation
import Security

enum BundledSecrets {
  private struct Request: Decodable {
    let name: String
    let value: String?
  }

  static func request(_ operation: String, _ payload: Data) throws -> Data {
    guard let request = try? JSONDecoder().decode(Request.self, from: payload),
      bundledSecretNames.contains(request.name), let bundle = Bundle.main.bundleIdentifier
    else {
      throw failure(errSecParam)
    }
    let query: [CFString: Any] = [
      kSecClass: kSecClassGenericPassword,
      kSecAttrService: bundle,
      kSecAttrAccount: request.name,
      kSecUseDataProtectionKeychain: true,
    ]
    switch operation {
    case "secret.get":
      var lookup = query
      lookup[kSecReturnData] = true
      lookup[kSecMatchLimit] = kSecMatchLimitOne
      var result: CFTypeRef?
      let status = SecItemCopyMatching(lookup as CFDictionary, &result)
      if status == errSecItemNotFound { return Data("null".utf8) }
      guard status == errSecSuccess else { throw failure(status) }
      guard let data = result as? Data, let value = String(data: data, encoding: .utf8) else {
        throw failure(errSecDecode)
      }
      return try JSONEncoder().encode(value)
    case "secret.set":
      guard let value = request.value else { throw failure(errSecParam) }
      let fields: [CFString: Any] = [
        kSecValueData: Data(value.utf8),
        kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
      ]
      var status = SecItemUpdate(query as CFDictionary, fields as CFDictionary)
      if status == errSecItemNotFound {
        status = SecItemAdd(query.merging(fields) { _, new in new } as CFDictionary, nil)
        if status == errSecDuplicateItem {
          status = SecItemUpdate(query as CFDictionary, fields as CFDictionary)
        }
      }
      guard status == errSecSuccess else { throw failure(status) }
    case "secret.forget":
      let status = SecItemDelete(query as CFDictionary)
      guard status == errSecSuccess || status == errSecItemNotFound else { throw failure(status) }
    default:
      throw failure(errSecParam)
    }
    return Data()
  }

  private static func failure(_ status: OSStatus) -> NSError {
    NSError(
      domain: NSOSStatusErrorDomain, code: Int(status),
      userInfo: [
        NSLocalizedDescriptionKey:
          "The app couldn’t access its session in Keychain (\(status)). Unlock the device and try again. If this persists, check the app’s secret permissions."
      ])
  }
}
