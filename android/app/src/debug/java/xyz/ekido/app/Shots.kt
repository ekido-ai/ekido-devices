package xyz.ekido.app

import android.app.Activity
import android.app.Application
import android.content.BroadcastReceiver
import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.PixelCopy
import java.io.File
import java.lang.ref.WeakReference

/**
 * Debug builds only: a picture of the app's own window, and nothing else that is on the phone's screen, such as somebody's messages.
 *
 * adb shell am broadcast -n xyz.ekido.app.debug/xyz.ekido.app.Shot
 * adb exec-out run-as xyz.ekido.app.debug cat files/shot.png > shot.png
 */
class Shot : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val window = shown?.get()?.window ?: return
        val view = window.decorView
        val picture = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
        val file = File(context.filesDir, "shot.png")
        file.delete()
        PixelCopy.request(window, picture, { result -> if (result == PixelCopy.SUCCESS) file.outputStream().use { picture.compress(Bitmap.CompressFormat.PNG, 100, it) } }, Handler(Looper.getMainLooper()))
    }

    companion object { var shown: WeakReference<Activity>? = null }
}

/** Starts with the app and remembers which of its screens is in front. It holds no data. */
class ShotStart : ContentProvider() {
    override fun onCreate(): Boolean {
        (context!!.applicationContext as Application).registerActivityLifecycleCallbacks(object : Application.ActivityLifecycleCallbacks {
            override fun onActivityResumed(activity: Activity) { Shot.shown = WeakReference(activity) }
            override fun onActivityPaused(activity: Activity) { Shot.shown = null }
            override fun onActivityCreated(activity: Activity, state: Bundle?) {}
            override fun onActivityStarted(activity: Activity) {}
            override fun onActivityStopped(activity: Activity) {}
            override fun onActivitySaveInstanceState(activity: Activity, state: Bundle) {}
            override fun onActivityDestroyed(activity: Activity) {}
        })
        return true
    }
    override fun query(uri: Uri, columns: Array<String>?, where: String?, values: Array<String>?, order: String?) = null
    override fun getType(uri: Uri) = null
    override fun insert(uri: Uri, values: ContentValues?) = null
    override fun delete(uri: Uri, where: String?, values: Array<String>?) = 0
    override fun update(uri: Uri, changed: ContentValues?, where: String?, values: Array<String>?) = 0
}
