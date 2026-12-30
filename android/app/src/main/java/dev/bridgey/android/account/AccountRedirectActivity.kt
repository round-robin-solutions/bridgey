package dev.bridgey.android.account

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import dev.bridgey.android.BridgeyApplication
import dev.bridgey.android.MainActivity
import dev.bridgey.android.ui.SettingsDeepLink

/**
 * Where the browser returns after Google ([ACCOUNT_REDIRECT]). Any app can open this address, so it decides nothing:
 * [AccountSignIn.returned] checks what came. The address goes no further than this process and is never logged.
 */
class AccountRedirectActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val app = (application as? BridgeyApplication)?.takeIf { it.isPrimaryUser }
        val uri = intent?.takeIf { it.action == Intent.ACTION_VIEW }?.dataString
        intent = Intent()
        if (app != null && uri != null && savedInstanceState == null) {
            app.accountOrNull?.returned(uri)
            startActivity(
                Intent(this, MainActivity::class.java).putExtra(SettingsDeepLink.EXTRA_SECTION, SettingsDeepLink.ACCOUNT)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP),
            )
        }
        finish()
    }
}
