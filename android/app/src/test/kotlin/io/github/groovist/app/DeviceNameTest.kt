// SPDX-License-Identifier: MIT

package io.github.groovist.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class DeviceNameTest {
    @Test
    fun usbCardsLoseTheirPrefix() {
        assertEquals("Studio 1810c", deviceName("USB-Audio - Studio 1810c"))
        assertEquals("USB-C to 3.5mm-Headphone Adapter", deviceName("USB-Audio - USB-C to 3.5mm-Headphone Adapter"))
    }

    @Test
    fun otherNamesStayAndBlankIsNone() {
        assertEquals("WH-1000XM4", deviceName("WH-1000XM4"))
        assertNull(deviceName("  "))
        assertNull(deviceName("USB-Audio - "))
    }
}
