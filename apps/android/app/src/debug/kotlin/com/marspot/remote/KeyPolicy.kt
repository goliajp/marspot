package com.marspot.remote

import android.os.Build

/** The emulator has no secure hardware; its keys still need the fingerprint. */
internal val acceptsSoftwareKeys = Build.HARDWARE == "ranchu"
