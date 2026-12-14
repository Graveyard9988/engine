package desu.inugram.helpers.plugins

internal fun pythonProviderAvailable() = true

internal fun resolvePythonClass(name: String): Class<*> = Class.forName(name)
