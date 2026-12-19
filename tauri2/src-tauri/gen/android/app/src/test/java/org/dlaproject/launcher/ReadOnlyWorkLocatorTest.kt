package org.dlaproject.launcher

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ReadOnlyWorkLocatorTest {
  @Test
  fun acceptsOnlyExactReadOnlyWorkLocators() {
    listOf(
      "dla-launcher://works/RJ00000104",
      "DLA-LAUNCHER://WORKS/bj12345",
      "dla-launcher://works/vj1234567890",
    ).forEach { locator ->
      assertTrue("rejected $locator", ReadOnlyWorkLocator.accepts(locator))
    }
  }

  @Test
  fun rejectsAliasesAndWriteCapableRoutesBeforeUrlParsing() {
    listOf(
      null,
      "",
      "https://works/RJ00000104",
      "dla-launcher://scanner/RJ00000104",
      "dla-launcher://import/RJ00000104",
      "dla-launcher://launch/RJ00000104",
      "dla-launcher://works.example/RJ00000104",
      "dla-launcher://user@works/RJ00000104",
      "dla-launcher://works:443/RJ00000104",
      "dla-launcher://works/RJ00000104?launch=true",
      "dla-launcher://works/RJ00000104?",
      "dla-launcher://works/RJ00000104#section",
      "dla-launcher://works/RJ00000104#",
      "dla-launcher://works/RJ00000104/extra",
      "dla-launcher://works/RJ00000104/",
      "dla-launcher://works/%52J00000104",
      "dla-launcher://works/%2e/RJ00000104",
      " dla-launcher://works/RJ00000104",
      "dla-launcher://works/RJ00000104 ",
      "dla-launcher://works/RJ1234",
      "dla-launcher://works/RJ12345678901",
      "dla-launcher://works/RJ12345.exe",
      "dla-launcher://workſ/RJ00000104",
      "dla-launcher://works/🧙12345",
      "🧙dla-launcher://works/RJ00000104",
    ).forEach { locator ->
      assertFalse("accepted $locator", ReadOnlyWorkLocator.accepts(locator))
    }
  }
}
