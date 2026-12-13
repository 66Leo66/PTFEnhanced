package io.unom.punktfunk.custom;

interface IKeyboardAccess {
    void destroy() = 16777114;
    boolean enable(boolean repairOnly) = 1;
}
