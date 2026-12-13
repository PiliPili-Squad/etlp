import { useState, useEffect } from "react";

/**
 * Track whether the document is currently visible so background timers and
 * polling loops pause while the window is hidden to the system tray.
 */
export function useDocumentVisible(): boolean {
    const [visible, setVisible] = useState(() => !document.hidden);

    useEffect(() => {
        const onVisibilityChange = () => {
            setVisible(!document.hidden);
        };
        document.addEventListener("visibilitychange", onVisibilityChange);
        return () => {
            document.removeEventListener("visibilitychange", onVisibilityChange);
        };
    }, []);

    return visible;
}
