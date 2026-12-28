package com.exteragram.messenger;

public enum IconPackType {
    DEFAULT, SOLAR, REMIX;

    public int getPrefId() {
        return ordinal();
    }
}
