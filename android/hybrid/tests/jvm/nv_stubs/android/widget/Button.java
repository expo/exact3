package android.widget;

import android.content.Context;
import android.view.View;

public class Button extends View {
    private CharSequence text;
    private OnClickListener listener;

    public Button(Context context) { super(context); }
    public CharSequence getText() { return text; }
    public void setText(CharSequence value) { text = value; }
    public void setOnClickListener(OnClickListener value) { listener = value; }

    public boolean performClick() {
        if (listener == null) return false;
        listener.onClick(this);
        return true;
    }
}
