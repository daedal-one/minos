_: prev: {
  cosmic-comp = prev.cosmic-comp.overrideAttrs (old: {
    patches = (old.patches or [ ]) ++ [
      # Upstream fixes from after 1.11.0. Without them the lock screen gets no keyboard input while
      # the workspace is empty, and a window can take the keyboard while the session is locked.
      # The first one is in 1.12.0. Drop each patch once nixpkgs has it.
      ../patches/cosmic-comp-lock-focus-empty-workspace.patch
      ../patches/cosmic-comp-lock-focus-keep.patch
      # Keep what is on the display (the boot splash) until a client has something to show, for at
      # most 20 s, rather than start with an empty frame. Needs the smithay patch below.
      ../patches/cosmic-comp-hold-first-frame.patch
    ];
    # smithay is a vendored crate, so `patches` does not reach it.
    postPatch = (old.postPatch or "") + ''
      patch -p1 -d "$cargoDepsCopy"/source-git-*/smithay-0.* < ${../patches/smithay-defer-first-frame.patch}
    '';
  });
}
