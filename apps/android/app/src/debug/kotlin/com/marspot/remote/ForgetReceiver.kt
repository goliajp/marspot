package com.marspot.remote

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/** Forgets the studio while a biometric prompt covers the button that does. */
class ForgetReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) =
        (context.applicationContext as MarspotApplication).forget()
}
