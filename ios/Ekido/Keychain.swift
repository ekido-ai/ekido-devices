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

    static func write(_ name: String, _ value: String?) {
        SecItemDelete(query(name) as CFDictionary)
        guard let value else { return }
        var item = query(name)
        item[kSecValueData as String] = Data(value.utf8)
        item[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        SecItemAdd(item as CFDictionary, nil)
    }

    static func forgetAll() {
        SecItemDelete([kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: "xyz.ekido.app"] as CFDictionary)
    }
}
