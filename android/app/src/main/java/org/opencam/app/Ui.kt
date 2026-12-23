package org.opencam.app

import android.app.Activity
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.os.Build
import android.view.Gravity
import android.view.View
import android.view.WindowInsets
import android.widget.LinearLayout
import android.widget.TextView

/** Petites fabriques de vues, pour garder les mêmes tailles et couleurs partout. */

fun Context.dp(value: Int) = (value * resources.displayMetrics.density + 0.5f).toInt()

private fun Context.box(color: Int, radius: Int = 6) = GradientDrawable().apply {
    setColor(color)
    cornerRadius = dp(radius).toFloat()
}

fun Context.pressable(color: Int) =
    RippleDrawable(ColorStateList.valueOf(0x33FFFFFF), box(color), box(0xFFFFFFFF.toInt()))

fun Context.label(text: String = "", size: Float = 16f, dim: Boolean = false, medium: Boolean = false) =
    TextView(this).apply {
        this.text = text
        textSize = size
        setTextColor(getColor(if (dim) R.color.text_dim else R.color.text))
        typeface = resources.getFont(if (medium) R.font.plex_medium else R.font.plex_regular)
    }

fun Context.button(text: String, main: Boolean = false, onClick: (View) -> Unit) =
    label(text, 15f, medium = true).apply {
        gravity = Gravity.CENTER
        minHeight = dp(48)
        setPadding(dp(16), dp(8), dp(16), dp(8))
        background = pressable(getColor(if (main) R.color.text else R.color.control))
        if (main) setTextColor(getColor(R.color.background))
        isClickable = true
        isFocusable = true
        accessibilityDelegate = object : View.AccessibilityDelegate() {
            override fun onInitializeAccessibilityNodeInfo(
                host: View, info: android.view.accessibility.AccessibilityNodeInfo,
            ) {
                super.onInitializeAccessibilityNodeInfo(host, info)
                info.className = "android.widget.Button"
            }
        }
        setOnClickListener(onClick)
    }

fun Context.column(vararg views: View) = LinearLayout(this).apply {
    orientation = LinearLayout.VERTICAL
    views.forEach { addView(it) }
}

fun wide(top: Int = 0, height: Int = LinearLayout.LayoutParams.WRAP_CONTENT, weight: Float = 0f) =
    LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, height, weight).apply { topMargin = top }

/** Pastille rouge, réservée à l'envoi en cours. */
fun Context.liveDot() = GradientDrawable().apply {
    shape = GradientDrawable.OVAL
    setColor(getColor(R.color.live))
    setBounds(0, 0, dp(8), dp(8))
}

/** Écarte le contenu des barres du système et de l'encoche. */
fun View.padForSystemBars(extra: Int = 0) {
    setOnApplyWindowInsetsListener { view, insets ->
        if (Build.VERSION.SDK_INT >= 30) {
            val bars = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
            view.setPadding(bars.left + extra, bars.top + extra, bars.right + extra, bars.bottom + extra)
        } else {
            @Suppress("DEPRECATION")
            view.setPadding(
                insets.systemWindowInsetLeft + extra, insets.systemWindowInsetTop + extra,
                insets.systemWindowInsetRight + extra, insets.systemWindowInsetBottom + extra,
            )
        }
        insets
    }
}

@Suppress("DEPRECATION")
fun Activity.drawBehindSystemBars() {
    if (Build.VERSION.SDK_INT >= 30) window.setDecorFitsSystemWindows(false)
    else window.decorView.systemUiVisibility = View.SYSTEM_UI_FLAG_LAYOUT_STABLE or
        View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN or View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
}
