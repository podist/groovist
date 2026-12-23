// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.content.ContentProvider
import android.content.ContentValues
import android.database.Cursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import java.io.File
import java.io.FileNotFoundException

/** The authority's suffix after the package (the manifest's `${applicationId}.artwork`). */
private const val AUTHORITY_SUFFIX = ".artwork"

/** A thumbnail's file name: its image's hash in hex (`core/src/art.rs`). */
private val THUMBNAIL = Regex("[0-9a-f]+\\.jpg")

/**
 * Where a browser (Android Auto) reads the cover thumbnail named [file]. Thumbnails are named
 * by their image's hash, so a new cover is a new URI (browsers cache by it).
 */
fun artworkUri(
    packageName: String,
    file: String,
): Uri =
    Uri
        .Builder()
        .scheme("content")
        .authority(packageName + AUTHORITY_SUFFIX)
        .appendPath(file)
        .build()

/**
 * Serves cover thumbnails to browsers that can't read groovist's files (Android Auto): read
 * only, thumbnails only, and only to apps granted a URI (the browser asking, by the service).
 */
class ArtworkProvider : ContentProvider() {
    override fun onCreate(): Boolean = true

    override fun getType(uri: Uri): String? = thumbnail(uri)?.let { "image/jpeg" }

    override fun openFile(
        uri: Uri,
        mode: String,
    ): ParcelFileDescriptor {
        if (mode != "r") throw SecurityException("read only")
        val file = thumbnail(uri)?.takeIf { it.isFile } ?: throw FileNotFoundException()
        return ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
    }

    /** The thumbnail [uri] names, in the app's art directory; null if it names anything else. */
    private fun thumbnail(uri: Uri): File? {
        val context = context ?: return null
        val name = uri.pathSegments.singleOrNull()?.takeIf { THUMBNAIL.matches(it) } ?: return null
        // Where Rust keeps them: library.db's directory, out of backups.
        return context.noBackupFilesDir.resolve("art").resolve(name)
    }

    override fun query(
        uri: Uri,
        projection: Array<out String>?,
        selection: String?,
        selectionArgs: Array<out String>?,
        sortOrder: String?,
    ): Cursor? = null

    override fun insert(
        uri: Uri,
        values: ContentValues?,
    ): Uri? = null

    override fun delete(
        uri: Uri,
        selection: String?,
        selectionArgs: Array<out String>?,
    ): Int = 0

    override fun update(
        uri: Uri,
        values: ContentValues?,
        selection: String?,
        selectionArgs: Array<out String>?,
    ): Int = 0
}
