plugins { id("com.android.application") }

android {
    namespace = "exact.astra"
    compileSdk = 36
    defaultConfig {
        applicationId = "dev.exact.astra.android"
        minSdk = 31
        targetSdk = 36
        versionCode = 1
        versionName = "0.1"
    }
    sourceSets["main"].assets.directories.add(providers.gradleProperty("exactPlanDir").get())
    sourceSets["main"].jniLibs.directories.add(providers.gradleProperty("exactJniDir").get())
}
