// A dialog over the window. Escape closes only the one on top.
import { motion } from "motion/react";
import { useEffect, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { CloseIcon } from "./Icons";

const open: symbol[] = [];

export function Modal({ title, onClose, children, wide }: { title: string; onClose: () => void; children: ReactNode; wide?: boolean }) {
  const close = useRef(onClose);
  close.current = onClose;
  useEffect(() => {
    const me = Symbol();
    open.push(me);
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || open[open.length - 1] !== me) return;
      e.stopImmediatePropagation();
      close.current();
    };
    window.addEventListener("keydown", key, true);
    return () => {
      open.splice(open.indexOf(me), 1);
      window.removeEventListener("keydown", key, true);
    };
  }, []);
  return createPortal(
    <motion.div className="fixed inset-0 z-40 grid place-items-center p-6" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}>
      <div className="absolute inset-0 bg-[rgba(30,27,24,.24)]" onClick={onClose} />
      <motion.div
        role="dialog"
        aria-modal
        aria-label={title}
        initial={{ opacity: 0, y: 14, scale: 0.97 }}
        animate={{ opacity: 1, y: 0, scale: 1 }}
        exit={{ opacity: 0, y: 8, scale: 0.98 }}
        transition={{ type: "spring", stiffness: 380, damping: 32 }}
        className={`sheet relative w-full p-6 ${wide ? "max-w-[620px]" : "max-w-[560px]"}`}
      >
        <div className="mb-4 flex items-center justify-between">
          <h2 className="text-[18px] font-[640] tracking-[-0.02em]">{title}</h2>
          <button className="btn btn-ghost btn-icon -mr-1.5 h-8 w-8" aria-label="Close" onClick={onClose}>
            <CloseIcon size={16} />
          </button>
        </div>
        {children}
      </motion.div>
    </motion.div>,
    document.body,
  );
}
