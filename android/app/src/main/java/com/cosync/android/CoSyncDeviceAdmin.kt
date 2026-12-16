package com.cosync.android

import android.app.admin.DeviceAdminReceiver

/**
 * The device administrator policy that lets a paired device lock the screen.
 *
 * The user enables it once, from the request that arrives with the first lock
 * request.
 */
class CoSyncDeviceAdmin : DeviceAdminReceiver()
