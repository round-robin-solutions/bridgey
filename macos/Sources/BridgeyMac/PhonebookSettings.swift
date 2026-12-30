import SwiftUI

/*
 * Phone > Contacts, and Phone > Call history: each a switch of its own, the phones it is for (off until allowed), and
 * Delete now while there is a copy. Drawn from `SettingsModel`, so the screenshots render it from sample state.
 */
struct PhonebookCard: View {
    let card: SettingsCardID
    let book: PhonebookBook
    let model: SettingsModel
    let actions: SettingsActions

    /// The Delete now row's name; search finds it by this.
    static func deleteTitle(_ book: PhonebookBook) -> String {
        book == .contacts ? L10n.text("phonebook.contacts.delete", fallback: "Contacts on this Mac")
            : L10n.text("phonebook.history.delete", fallback: "Call history on this Mac")
    }

    var body: some View {
        // The one line says what the switch does with something private: a copy stays here.
        FeatureCard(card: card, detail: book.feature.subtitle, toggle: featureToggle(book.feature, model, actions)) {
            if model.globalFeatures[book.feature] == true {
                DeviceChoicesRow(feature: card.title, chips: DeviceChoices.phonebook(book, model, actions))
                if model.phonebookKept.contains(book) {
                    SettingsRow(title: Self.deleteTitle(book), subtitle: nil) {
                        Button(L10n.text("phonebook.delete", fallback: "Delete now")) { actions.deletePhonebook(book) }
                            .buttonStyle(PillButtonStyle(kind: .danger, height: 28))
                    }
                }
            }
        }
    }
}
