import Foundation
import Security

/// Secrets stay on this iPhone: not in a backup, not on another device.
enum Keychain {
    private static func query(_ name: String) -> [String: Any] {
        [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: "xyz.ekido.app", kSecAttrAccount as String: name]
    }

    static func read(_ name: String) -> String? {
        var ask = query(name)
        ask[kSecReturnData as String] = true
        var found: CFTypeRef?
        guard SecItemCopyMatching(ask as CFDictionary, &found) == errSecSuccess, let data = found as? Data else { return nil }
        return String(data: data, encoding: .utf8)
    }

    /// Puts the new value in the old one's place, so when it can't be saved the old one is still there.
    static func write(_ name: String, _ value: String) throws {
        let secret: [String: Any] = [kSecValueData as String: Data(value.utf8), kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlockedThisDeviceOnly]
        var status = SecItemUpdate(query(name) as CFDictionary, secret as CFDictionary)
        if status == errSecItemNotFound { status = SecItemAdd(query(name).merging(secret) { $1 } as CFDictionary, nil) }
        guard status == errSecSuccess else {
            throw Trouble(status: 0, code: "KEYCHAIN_\(status)", message: String(localized: "This iPhone couldn't store that safely. Try again."))
        }
    }

    static func remove(_ name: String) throws { try gone(query(name)) }

    static func forgetAll() throws { try gone([kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: "xyz.ekido.app"]) }

    /// The tests let this refuse.
    static var delete: (CFDictionary) -> OSStatus = SecItemDelete

    private static func gone(_ what: [String: Any]) throws {
        let status = delete(what as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw Trouble(status: 0, code: "KEYCHAIN_\(status)", message: String(localized: "This iPhone couldn't remove your sign-in. Try again."))
        }
    }
}
