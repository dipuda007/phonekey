package com.android.internal.view;

import android.view.InputQueue;
import android.view.PendingInsetsController;
import android.view.SurfaceHolder;

/**
 * Compile-time stub of a hidden framework interface (the real one is used on the phone).
 *
 * A root view that implements it and returns a callback from willYouTakeTheSurface() draws its
 * window surface itself, and ViewRootImpl skips its hardware-acceleration setup. That setup
 * crashes on some vendor builds (HyperOS force-dark hook) when called from app_process.
 */
public interface RootViewSurfaceTaker {
    SurfaceHolder.Callback2 willYouTakeTheSurface();

    void setSurfaceType(int type);

    void setSurfaceFormat(int format);

    void setSurfaceKeepScreenOn(boolean keepOn);

    InputQueue.Callback willYouTakeTheInputQueue();

    void onRootViewScrollYChanged(int scrollY);

    /** Android 11+. */
    PendingInsetsController providePendingInsetsController();
}
