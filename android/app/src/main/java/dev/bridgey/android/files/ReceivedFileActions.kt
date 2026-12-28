package dev.bridgey.android.files

import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.DocumentsContract
import android.provider.MediaStore
import android.webkit.MimeTypeMap

internal const val APK_MIME_TYPE = "application/vnd.android.package-archive"
private const val EXTERNAL_DOCUMENTS = "com.android.externalstorage.documents"
private const val RECEIVED_FOLDER = "Download/Bridgey"

/**
 * The type a received file opens with: from the stored name's extension, never the type the sender claimed. Only a
 * file named .apk gets the installer's type, so a package under any other name cannot reach the installer. Null for
 * an unknown type.
 */
internal fun receivedFileOpenType(name: String, typeForExtension: (String) -> String?): String? {
    val extension = name.substringAfterLast('.', "").lowercase()
    if (extension.isEmpty()) return null
    if (extension == "apk") return APK_MIME_TYPE
    return typeForExtension(extension)?.takeIf { it.isNotBlank() && !it.equals(APK_MIME_TYPE, ignoreCase = true) }
}

/** The document ID of the folder holding [documentId] ("primary:Pictures/a.jpg" is in "primary:Pictures"), or null. */
internal fun parentDocumentId(documentId: String): String? {
    val path = documentId.substringAfter(':', "")
    if (path.isEmpty()) return null
    return documentId.substringBefore(':') + ":" + path.substringBeforeLast('/', "")
}

/** What a person can do with a file or folder another device sent: the notification and the activity list use these. */
object ReceivedFileActions {
    /** Opens the file; an APK opens Android's installer. False when nothing can open it. */
    fun open(context: Context, uri: Uri, name: String): Boolean {
        if (isFolder(context, uri)) return showFolder(context, uri)
        val type = openType(name) ?: return false
        if (type == APK_MIME_TYPE && !mayAskToInstall(context)) return false
        return start(
            context,
            Intent(Intent.ACTION_VIEW).setDataAndType(uri, type).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION),
        )
    }

    fun share(context: Context, uri: Uri, name: String): Boolean {
        val send = Intent(Intent.ACTION_SEND)
            .setType(openType(name) ?: "application/octet-stream")
            .putExtra(Intent.EXTRA_STREAM, uri)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        // The chooser passes the read grant on through the clip.
        send.clipData = ClipData.newRawUri("", uri)
        return start(context, Intent.createChooser(send, null).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION))
    }

    /** The folder it is in, or Download/Bridgey when unknown. */
    fun showInFolder(context: Context, uri: Uri?): Boolean {
        if (uri != null && isFolder(context, uri) && showFolder(context, uri)) return true
        val folder = uri?.let { runCatching { folderDocumentId(context, it) }.getOrNull() }
        if (folder != null && folder != RECEIVED_FOLDER_ID && showFolder(context, folderUri(folder))) return true
        return showFolder(context, folderUri(RECEIVED_FOLDER_ID))
    }

    /** Off the main thread. */
    fun exists(context: Context, uri: Uri): Boolean = runCatching {
        val resolver = context.contentResolver
        val listed = resolver.query(uri, null, null, null, null)?.use { it.moveToFirst() } == true
        // MediaStore can still list a file that a file manager has just deleted: opening it tells.
        listed && (uri.authority != MediaStore.AUTHORITY || resolver.openFileDescriptor(uri, "r")?.use { true } == true)
    }.getOrDefault(false)

    internal fun openType(name: String): String? =
        receivedFileOpenType(name) { MimeTypeMap.getSingleton().getMimeTypeFromExtension(it) }

    private const val RECEIVED_FOLDER_ID = "primary:$RECEIVED_FOLDER"

    private fun folderUri(documentId: String): Uri = DocumentsContract.buildDocumentUri(EXTERNAL_DOCUMENTS, documentId)

    /** Android's installer closes at once for an app that does not declare the permission (the Google Play build). */
    private fun mayAskToInstall(context: Context): Boolean = runCatching {
        context.packageManager.getPackageInfo(context.packageName, PackageManager.GET_PERMISSIONS)
            .requestedPermissions?.contains(android.Manifest.permission.REQUEST_INSTALL_PACKAGES) == true
    }.getOrDefault(false)

    private fun isFolder(context: Context, uri: Uri): Boolean = uri.authority != MediaStore.AUTHORITY &&
        runCatching { context.contentResolver.getType(uri) }.getOrNull() == DocumentsContract.Document.MIME_TYPE_DIR

    private fun folderDocumentId(context: Context, uri: Uri): String? {
        if (uri.authority == EXTERNAL_DOCUMENTS) return parentDocumentId(DocumentsContract.getDocumentId(uri))
        if (uri.authority != MediaStore.AUTHORITY || Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return null
        return context.contentResolver.query(uri, arrayOf(MediaStore.MediaColumns.RELATIVE_PATH), null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) cursor.getString(0)?.trim('/')?.takeIf { it.isNotEmpty() }?.let { "primary:$it" } else null
        }
    }

    // Started without asking first whether an app can: Android hides most apps from that question, the Files app too.
    private fun showFolder(context: Context, folder: Uri): Boolean = start(
        context,
        Intent(Intent.ACTION_VIEW)
            .setDataAndType(folder, DocumentsContract.Document.MIME_TYPE_DIR)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION),
    )

    private fun start(context: Context, intent: Intent): Boolean =
        runCatching { context.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }.isSuccess
}
