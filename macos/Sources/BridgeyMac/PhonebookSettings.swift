import SwiftUI

/*
 * Phone > Contacts, and Phone > Call history: each a switch of its own, the phones it is for (off until allowed).
 * Turning it off deletes the copy. Drawn from `SettingsModel`, so the screenshots render it from sample state.
 */
struct PhonebookCard: View {
    let card: SettingsCardID
    let book: PhonebookBook
    let model: SettingsModel
    let actions: SettingsActions

    var body: some View {
        // The one line says what the switch does with something private: a copy stays here.
        FeatureCard(card: card, detail: book.feature.subtitle, toggle: featureToggle(book.feature, model, actions)) {
            if model.globalFeatures[book.feature] == true {
                DeviceChoicesRow(feature: card.title, chips: DeviceChoices.phonebook(book, model, actions))
            }
        }
    }
}
