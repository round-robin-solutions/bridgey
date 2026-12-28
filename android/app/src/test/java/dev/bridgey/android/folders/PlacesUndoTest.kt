package dev.bridgey.android.folders

import android.app.Application
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config

/** Removing a place can be undone: Android's folder permission is given back only once it cannot. */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = Application::class)
class PlacesUndoTest {
    private val context get() = ApplicationProvider.getApplicationContext<Application>()
    private val tree = "content://com.android.externalstorage.documents/tree/primary%3ATrips"
    private val id = "q3Jx0bVv1eG7tq8Wm2l5wA"

    @Before
    fun grantAPlace() {
        context.contentResolver.takePersistableUriPermission(Uri.parse(tree), Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION)
        val place = JSONObject().put("placeId", id).put("treeUri", tree).put("label", "Trips").put("addedAt", 1L)
        context.getSharedPreferences("bridgey.places", Context.MODE_PRIVATE).edit().putString("places", JSONArray().put(place).toString()).commit()
    }

    @Test
    fun aRemovedPlaceComesBackWithItsPermission() {
        val store = PlacesStore(context)
        val place = store.remove(id)!!
        assertTrue("gone for every device at once", store.places.value.isEmpty())
        assertTrue(store.hasGrant(tree))
        assertTrue(store.undoRemoval(place))
        assertEquals(listOf(place), store.places.value)
        assertEquals(listOf(place), PlacesStore(context).places.value)
        assertTrue(store.hasGrant(tree))
    }

    @Test
    fun onceFinishedThePermissionIsGivenBack() {
        val store = PlacesStore(context)
        val place = store.remove(id)!!
        store.finishRemoval(place)
        assertFalse(store.hasGrant(tree))
        assertFalse("too late to undo", store.undoRemoval(place))
        assertTrue(store.places.value.isEmpty())
    }

    @Test
    fun aRemovalOpenWhenBridgeyStoppedIsFinishedAtTheNextStart() {
        PlacesStore(context).remove(id)
        val next = PlacesStore(context)
        assertTrue(next.places.value.isEmpty())
        assertFalse(next.hasGrant(tree))
    }
}
