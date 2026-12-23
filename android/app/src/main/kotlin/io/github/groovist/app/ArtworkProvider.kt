// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.content.ContentProvider
import android.content.ContentValues
import android.database.Cursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import java.io.File
import java.io.FileNotFoundException
import java.security.MessageDigest

/** The authority's suffix after the package (the manifest's `${applicationId}.artwork`). */
private const val AUTHORITY_SUFFIX = ".artwork"

/** The path segment before an album's title, for its placeholder ([placeholderPng]). */
private const val TITLE_SEGMENT = "title"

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

/** Where a browser reads the placeholder for an album without a cover, titled [title]. */
fun placeholderUri(
    packageName: String,
    title: String,
): Uri =
    Uri
        .Builder()
        .scheme("content")
        .authority(packageName + AUTHORITY_SUFFIX)
        .appendPath(TITLE_SEGMENT)
        .appendPath(title)
        .build()

/**
 * Serves cover thumbnails to browsers that can't read groovist's files (Android Auto): read
 * only, thumbnails only, and only to apps granted a URI (the browser asking, by the service).
 */
class ArtworkProvider : ContentProvider() {
    override fun onCreate(): Boolean = true

    override fun getType(uri: Uri): String? =
        when {
            titleOf(uri) != null -> "image/png"
            thumbnail(uri) != null -> "image/jpeg"
            else -> null
        }

    override fun openFile(
        uri: Uri,
        mode: String,
    ): ParcelFileDescriptor {
        if (mode != "r") throw SecurityException("read only")
        titleOf(uri)?.let { return ParcelFileDescriptor.open(placeholder(it), ParcelFileDescriptor.MODE_READ_ONLY) }
        val file = thumbnail(uri)?.takeIf { it.isFile } ?: throw FileNotFoundException()
        return ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
    }

    /** The album title [uri] asks a placeholder for; null if it asks for something else. */
    private fun titleOf(uri: Uri): String? = uri.pathSegments.takeIf { it.size == 2 && it[0] == TITLE_SEGMENT }?.get(1)

    /** [title]'s placeholder, drawn once into the cache. */
    private fun placeholder(title: String): File {
        val context = context ?: throw FileNotFoundException()
        val digest = MessageDigest.getInstance("SHA-256").digest(title.toByteArray())
        val name = digest.joinToString("") { "%02x".format(it) }.take(32) + ".png"
        val dir = context.cacheDir.resolve("placeholders").apply { mkdirs() }
        val file = dir.resolve(name)
        if (!file.isFile) {
            // Whole or not at all: a reader never sees half a file.
            val part = File.createTempFile(name, ".part", dir)
            part.writeBytes(placeholderPng(context, title))
            if (!part.renameTo(file)) part.delete()
        }
        return file.takeIf { it.isFile } ?: throw FileNotFoundException()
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
