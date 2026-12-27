package dev.bridgey.android

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.DocumentsContract
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStoreOwner
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import dev.bridgey.android.browse.DocumentItem
import dev.bridgey.android.browse.FolderSource
import dev.bridgey.android.browse.MediaAccess
import dev.bridgey.android.browse.MediaAccessRules
import dev.bridgey.android.browse.MediaItem
import dev.bridgey.android.browse.MediaQuery
import dev.bridgey.android.browse.MediaStoreLibrary
import dev.bridgey.android.browse.TreeDocumentIndex
import dev.bridgey.android.folders.DEFAULT_PLACE_ID
import dev.bridgey.android.folders.PlacesStore
import dev.bridgey.android.sharing.HoldResult
import dev.bridgey.android.ui.attach.AndroidMediaThumbnails
import dev.bridgey.android.ui.attach.AttachActions
import dev.bridgey.android.ui.attach.AttachDraftOwner
import dev.bridgey.android.ui.attach.AttachFolder
import dev.bridgey.android.ui.attach.AttachKeys
import dev.bridgey.android.ui.attach.AttachSelection
import dev.bridgey.android.ui.attach.AttachSheetContent
import dev.bridgey.android.ui.attach.AttachRequests
import dev.bridgey.android.ui.attach.AttachState
import dev.bridgey.android.ui.attach.AttachTab
import dev.bridgey.android.ui.attach.LocalMediaThumbnails
import dev.bridgey.android.ui.attach.MediaPicks
import dev.bridgey.android.ui.attach.MediaPrompt
import dev.bridgey.android.ui.attach.MediaThumbnails
import dev.bridgey.android.ui.attach.attachTargets
import dev.bridgey.android.ui.attach.requestedTarget
import dev.bridgey.android.ui.theme.BridgeyTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** The last tab, target and whether the documents card was put away. On this phone only. */
class AttachPreferences(context: Context) {
    private val preferences = context.applicationContext.getSharedPreferences("bridgey.attach", Context.MODE_PRIVATE)

    var tab: AttachTab
        get() = AttachTab.entries.firstOrNull { it.name == preferences.getString(KEY_TAB, null) } ?: AttachTab.MEDIA
        set(value) = preferences.edit().putString(KEY_TAB, value.name).apply()

    var lastTarget: String?
        get() = preferences.getString(KEY_TARGET, null)
        set(value) = preferences.edit().putString(KEY_TARGET, value).apply()

    var documentsCardDismissed: Boolean
        get() = preferences.getBoolean(KEY_DOCUMENTS_CARD, false)
        set(value) = preferences.edit().putBoolean(KEY_DOCUMENTS_CARD, value).apply()

    var mediaAsked: Boolean
        get() = preferences.getBoolean(KEY_MEDIA_ASKED, false)
        set(value) = preferences.edit().putBoolean(KEY_MEDIA_ASKED, value).apply()

    private companion object {
        const val KEY_TAB = "tab"
        const val KEY_TARGET = "target"
        const val KEY_DOCUMENTS_CARD = "documents_card_dismissed"
        const val KEY_MEDIA_ASKED = "media_asked"
    }
}

/** Opens the attach sheet aimed at a device (null: the selected one). */
class AttachUi internal constructor(
    val open: (deviceId: String?) -> Unit,
    internal val visible: Boolean,
    internal val state: AttachState,
    internal val actions: AttachActions,
    internal val thumbnails: MediaThumbnails,
    internal val dismiss: () -> Unit,
)

private const val MEDIA_PAGE = 120

/** Where "Let Bridgey see your documents" opens the folder picker: Documents on internal storage. */
private val DOCUMENTS_URI: Uri get() = DocumentsContract.buildDocumentUri(PlacesStore.EXTERNAL_STORAGE_AUTHORITY, "primary:Documents")

@Composable
fun rememberAttachUi(pairing: PairingCoordinator, snackbar: SnackbarHostState): AttachUi {
    val context = LocalContext.current
    val activity = context as? Activity
    val scope = rememberCoroutineScope()
    val preferences = remember { AttachPreferences(context) }
    val draftOwner = remember(activity, pairing) {
        val factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T = AttachDraftOwner(context, pairing) as T
        }
        if (activity is ViewModelStoreOwner) ViewModelProvider(activity, factory)[AttachDraftOwner::class.java]
        else AttachDraftOwner(context, pairing)
    }
    DisposableEffect(draftOwner) { onDispose { if (activity !is ViewModelStoreOwner) draftOwner.detach() } }
    val draftStore = draftOwner.store
    val draft by draftStore.state.collectAsStateWithLifecycle()
    val visible = draft.visible
    val targetId = draft.targetId
    val selection = draft.selection
    val browsedFiles = draft.files.map(Uri::parse)
    val browsedFolder = draft.folder?.let(Uri::parse)
    val thumbnails = remember { AndroidMediaThumbnails(context.contentResolver) }
    val connections by pairing.connections.collectAsStateWithLifecycle()
    val trustedTargets by pairing.trustedDevices.collectAsStateWithLifecycle()
    val routingRevision by pairing.presenceRevision.collectAsStateWithLifecycle()
    val places by pairing.placesStore.places.collectAsStateWithLifecycle()
    var tab by remember { mutableStateOf(preferences.tab) }
    var access by remember { mutableStateOf(MediaAccess.NONE) }
    var prompt by remember { mutableStateOf(MediaPrompt.ASK) }
    var media by remember { mutableStateOf(emptyList<MediaItem>()) }
    var mediaMore by remember { mutableStateOf(false) }
    var loadingMedia by remember { mutableStateOf(false) }
    var documents by remember { mutableStateOf(emptyList<DocumentItem>()) }
    var indexing by remember { mutableStateOf(false) }
    var folders by remember { mutableStateOf(emptyList<AttachFolder>()) }
    var cardDismissed by remember { mutableStateOf(preferences.documentsCardDismissed) }
    var reload by remember { mutableIntStateOf(0) }
    var pickedMedia by remember { mutableStateOf(emptyMap<String, MediaItem>()) }
    // Send is reading the picks from storage; nothing may change until it has them.
    var preparing by remember { mutableStateOf(false) }

    fun refreshAccess() {
        access = pairing.mediaLibrary.access()
    }

    fun say(text: String) {
        scope.launch {
            snackbar.currentSnackbarData?.dismiss()
            snackbar.showSnackbar(text)
        }
    }

    val targets = remember(connections, trustedTargets, routingRevision) {
        attachTargets(context, pairing)
    }

    val mediaPermission = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        preferences.mediaAsked = true
        refreshAccess()
        if (access == MediaAccess.NONE && activity != null) {
            val main = MediaAccessRules.request(Build.VERSION.SDK_INT).first()
            if (!activity.shouldShowRequestPermissionRationale(main)) prompt = MediaPrompt.OPEN_SETTINGS
        }
        reload++
    }
    val documentsTree = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        scope.launch(Dispatchers.IO) {
            when (val result = pairing.placesStore.add(uri)) {
                is PlacesStore.AddResult.Added -> say(context.getString(R.string.places_added, result.place.label))
                is PlacesStore.AddResult.Existing -> Unit
                PlacesStore.AddResult.Full -> say(context.getString(R.string.places_full))
                PlacesStore.AddResult.NotUsable -> say(context.getString(R.string.attach_documents_not_usable))
            }
            pairing.documentIndex.placesChanged()
            withContext(Dispatchers.Main) { reload++ }
        }
    }
    val browseFiles = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        if (uris.isNotEmpty()) {
            if (!draftStore.addFiles(uris.map(Uri::toString))) say(context.getString(R.string.attach_draft_not_kept))
        }
    }
    val browseFolder = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        // Retain read access while the person confirms; the folder sender adopts it only after queueing.
        if (!draftStore.addFolder(uri.toString())) say(context.getString(R.string.attach_draft_not_kept))
    }

    // Access can change in system Settings while the app is away.
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            val before = access
            refreshAccess()
            if (access != before) reload++
        }
    }

    // Photos and videos: the first page as soon as the sheet opens, again when MediaStore changes. A reload keeps as much
    // of the grid as was loaded, so a new photo does not throw the person back to the top.
    val generation = (pairing.mediaLibrary as? MediaStoreLibrary)?.generations?.collectAsStateWithLifecycle()?.value ?: 0L
    LaunchedEffect(visible, access, generation, reload) {
        if (!visible || access == MediaAccess.NONE) {
            if (access == MediaAccess.NONE) media = emptyList()
            return@LaunchedEffect
        }
        val wanted = media.size.coerceIn(MEDIA_PAGE, MediaQuery.MAX_PAGE)
        val first = withContext(Dispatchers.IO) { pairing.mediaLibrary.page(0, wanted) }
        media = first
        mediaMore = first.size >= wanted
        thumbnails.prefetch(first.take(24))
    }

    // Picks outlive the loaded pages: keep each one's item, for its size and for Send.
    LaunchedEffect(selection, media, access) {
        val known = media + pickedMedia.values
        pickedMedia = withContext(Dispatchers.IO) { MediaPicks.resolve(selection, known, pairing.mediaLibrary::item) }
    }

    // Send files from the launcher. During setup there is nothing to send to.
    val request by AttachRequests.pending.collectAsStateWithLifecycle()
    LaunchedEffect(request, trustedTargets) {
        val asked = request ?: return@LaunchedEffect
        AttachRequests.handled()
        if (trustedTargets.isEmpty()) return@LaunchedEffect
        draftStore.open(requestedTarget(
            asked.deviceId, targets, pairing.suggestedDevice(BridgeyFeature.FILES).deviceId, preferences.lastTarget,
            trustedTargets.filterNot { it.isAgent }.mapTo(HashSet()) { it.id },
        ))
        refreshAccess()
    }

    // Documents from the cached index at once; the refresh replaces them when it finishes.
    val indexUpdates = (pairing.documentIndex as? TreeDocumentIndex)?.updates?.collectAsStateWithLifecycle()?.value ?: 0L
    LaunchedEffect(visible, indexUpdates, reload, places) {
        if (!visible) return@LaunchedEffect
        pairing.documentIndex.refreshIfStale()
        val list = withContext(Dispatchers.IO) { pairing.documentIndex.recent(0, 500) }
        documents = list
        indexing = pairing.documentIndex.indexing
        val refs = withContext(Dispatchers.IO) { pairing.placeDirectory.places() }
        folders = refs.map { ref ->
            AttachFolder(
                ref.placeId, ref.label,
                if (ref.placeId == DEFAULT_PLACE_ID) context.getString(R.string.place_default_detail) else ref.storageTitle,
                ref.available, isDefault = ref.placeId == DEFAULT_PLACE_ID,
            )
        }
    }

    val target = targets.firstOrNull { it.deviceId == targetId }
    val state = AttachState(
        tab = tab,
        mediaAccess = access,
        mediaPrompt = prompt,
        media = media,
        mediaMore = mediaMore,
        documents = documents,
        documentsIndexing = indexing,
        showDocumentsCard = places.isEmpty() && !cardDismissed,
        hasDocumentPlace = places.isNotEmpty(),
        folders = folders,
        canSendFolders = target?.available == true && pairing.canSendFolders(target.deviceId),
        selection = selection,
        targets = targets,
        targetId = targetId,
        extraSelectionCount = browsedFiles.size + if (browsedFolder != null) 1 else 0,
        submitting = draft.submitting || preparing,
        pickedMedia = pickedMedia.values.toList(),
    )

    fun openSettings() {
        context.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null)))
    }

    /** Every pick is resolved by now; one without an item was deleted, and stays in the draft with a word. */
    fun submit(deviceId: String, picks: Map<String, MediaItem>) {
        if (!draftStore.pendingAccessAvailable()) {
            say(context.getString(R.string.attach_draft_access_lost))
            return
        }
        val sending = draftStore.value
        val selectedFiles = sending.selection.mapNotNull { key ->
            when {
                key.startsWith(AttachKeys.MEDIA) -> picks[key]?.let { key to it.uri }
                key.startsWith(AttachKeys.DOCUMENT) -> key to key.removePrefix(AttachKeys.DOCUMENT)
                else -> null
            }
        }
        val allFiles = (sending.files + selectedFiles.map { it.second }).distinct()
        val folderRequests = buildList<Pair<FolderSource, String?>> {
            sending.folder?.let { add(FolderSource.Tree(it) to null) }
            sending.selection.filter { it.startsWith(AttachKeys.FOLDER) }.forEach { key ->
                add(FolderSource.Place(key.removePrefix(AttachKeys.FOLDER)) to key)
            }
        }
        if (pairing.filesCanWaitFor(deviceId)) {
            val name = targets.firstOrNull { it.deviceId == deviceId }?.name.orEmpty()
            if (folderRequests.isNotEmpty()) {
                say(context.getString(R.string.ux_share_folders_need_connection, name))
                return
            }
            if (allFiles.isEmpty()) {
                say(context.getString(R.string.attach_draft_not_queued))
                return
            }
            preparing = true
            scope.launch {
                val waiting = pairing.waitingFiles
                // The queue owns what it took. A pick that no longer exists is still there to be seen.
                var left = emptyList<String>()
                val kept = try {
                    when (val held = waiting.sources.hold(allFiles.map(Uri::parse), lasting = true, own = true)) {
                        // Queued and out of the draft together, or turning the phone here would leave them to be sent twice.
                        is HoldResult.Held -> withContext(NonCancellable) {
                            withContext(Dispatchers.IO) { waiting.add(deviceId, name, held.files) }.also { added ->
                                if (added) {
                                    val done = selectedFiles.map { it.first }.toSet()
                                    left = draftStore.value.selection.filterNot { it in done }
                                    preferences.lastTarget = deviceId
                                    draftStore.cancel()
                                    if (left.isNotEmpty()) {
                                        draftStore.open(deviceId)
                                        draftStore.select(left)
                                    }
                                }
                            }
                        }
                        else -> null
                    }
                } finally {
                    preparing = false
                }
                when (kept) {
                    true -> say(if (left.isEmpty()) context.getString(R.string.ux_share_will_send, name) else context.getString(R.string.attach_draft_not_queued))
                    false -> say(context.getString(R.string.ux_share_too_many))
                    null -> say(context.getString(R.string.file_status_unreadable))
                }
            }
            return
        }
        val treeUris = folderRequests.mapNotNull { (source, _) -> (source as? FolderSource.Tree)?.treeUri }
        if (!draftStore.beginSubmission(allFiles, treeUris)) {
            say(context.getString(R.string.attach_draft_not_queued))
            return
        }
        var acknowledgementFailed = false
        val accepted = pairing.sendFilesForShare(allFiles.map(Uri::parse), deviceId)
        allFiles.zip(accepted).forEach { (uri, transferId) ->
            if (!draftStore.fileQueued(uri, transferId, selectedFiles.filter { it.second == uri }.map { it.first }.toSet()))
                acknowledgementFailed = true
        }
        if (acknowledgementFailed) {
            // An accepted item was not recorded: keep the gate closed and do not queue more work.
            say(context.getString(R.string.attach_draft_not_queued))
            return
        }
        var remaining = folderRequests.size
        fun finishSubmission() {
            val recorded = draftStore.submissionFinished()
            if (!recorded || acknowledgementFailed || draftStore.value.hasContent) say(context.getString(R.string.attach_draft_not_queued))
            else preferences.lastTarget = deviceId
        }
        if (remaining == 0) finishSubmission()
        folderRequests.forEach { (source, key) ->
            pairing.sendFolderForShare(source, deviceId) { transferId ->
                if (transferId != null && !draftStore.folderQueued((source as? FolderSource.Tree)?.treeUri, transferId, key))
                    acknowledgementFailed = true
                remaining--
                if (remaining == 0) finishSubmission()
            }
        }
    }

    val actions = AttachActions(
        selectTab = {
            tab = it
            preferences.tab = it
        },
        toggle = { key ->
            if (!preparing && !draftStore.select(AttachSelection.toggle(draftStore.value.selection, key))) say(context.getString(R.string.attach_draft_not_kept))
        },
        updateSelection = { change ->
            if (!preparing && !draftStore.select(change(draftStore.value.selection).distinct().take(AttachSelection.MAX))) say(context.getString(R.string.attach_draft_not_kept))
        },
        requestMedia = { mediaPermission.launch(MediaAccessRules.request(Build.VERSION.SDK_INT)) },
        // Android 14 shows its photo picker again for the selected-photos permission.
        selectMorePhotos = { mediaPermission.launch(MediaAccessRules.request(Build.VERSION.SDK_INT)) },
        allowAllPhotos = ::openSettings,
        loadMoreMedia = {
            if (!loadingMedia && mediaMore) {
                loadingMedia = true
                scope.launch {
                    val offset = media.size
                    val next = withContext(Dispatchers.IO) { pairing.mediaLibrary.page(offset, MEDIA_PAGE) }
                    if (media.size == offset) media = media + next
                    mediaMore = next.size >= MEDIA_PAGE
                    loadingMedia = false
                }
            }
        },
        grantDocuments = { documentsTree.launch(DOCUMENTS_URI) },
        dismissDocumentsCard = {
            cardDismissed = true
            preferences.documentsCardDismissed = true
        },
        addFolder = { documentsTree.launch(null) },
        browseFiles = { if (!draftStore.value.submitting) browseFiles.launch(arrayOf("*/*")) },
        browseFolder = { if (!draftStore.value.submitting) browseFolder.launch(null) },
        pickTarget = { if (draftStore.target(it)) preferences.lastTarget = it },
        send = send@{
            val deviceId = targetId
            if (preparing || draftStore.value.submitting) return@send
            if (deviceId == null || !pairing.filesCanWaitFor(deviceId) &&
                (pairing.connections.value.none { it.deviceId == deviceId } || !pairing.canSendFilesTo(deviceId))) {
                say(context.getString(R.string.destination_unavailable))
                return@send
            }
            if ((browsedFolder != null || selection.any { it.startsWith(AttachKeys.FOLDER) }) &&
                !pairing.filesCanWaitFor(deviceId) && !pairing.canSendFolders(deviceId)) {
                say(context.getString(R.string.destination_feature_off))
                return@send
            }
            val picks = draftStore.value.selection.filter { MediaPicks.mediaId(it) != null }
            val known = media + pickedMedia.values
            val loaded = MediaPicks.resolve(picks, known) { null }
            if (loaded.size == picks.size) {
                submit(deviceId, loaded)
                return@send
            }
            preparing = true
            scope.launch {
                val found = try {
                    withContext(Dispatchers.IO) { MediaPicks.resolve(picks, known, pairing.mediaLibrary::item) }
                } finally {
                    preparing = false
                }
                submit(deviceId, found)
            }
        },
        close = { if (!preparing) draftStore.cancel() },
    )

    return AttachUi(
        open = { deviceId ->
            draftStore.open(deviceId)
            refreshAccess()
        },
        visible = visible,
        state = state,
        actions = actions,
        thumbnails = thumbnails,
        dismiss = { draftStore.dismiss() },
    )
}

/** Dismissing hides the sheet but retains its draft; only Cancel or accepted queueing removes selections. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AttachSheetHost(ui: AttachUi) {
    if (!ui.visible) return
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(onDismissRequest = ui.dismiss, sheetState = sheet, containerColor = BridgeyTheme.colors.surface2) {
        CompositionLocalProvider(LocalMediaThumbnails provides ui.thumbnails) {
            AttachSheetContent(ui.state, ui.actions)
        }
    }
}
