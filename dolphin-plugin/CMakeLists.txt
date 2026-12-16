cmake_minimum_required(VERSION 3.20)
project(pdm_dolphin_plugin CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_AUTOMOC ON)

find_package(ECM REQUIRED NO_MODULE)
set(CMAKE_MODULE_PATH ${ECM_MODULE_PATH} ${CMAKE_MODULE_PATH})
find_package(KF6 REQUIRED COMPONENTS CoreAddons I18n KIO WidgetsAddons)
find_package(Qt6 REQUIRED COMPONENTS Network)

# ECM's KDEInstallDirs may leave these unset on minimal systems; provide
# sane distro defaults (override with -DKDE_INSTALL_PLUGINDIR=...).
if(NOT KDE_INSTALL_PLUGINDIR)
    set(KDE_INSTALL_PLUGINDIR "/usr/lib/qt6/plugins" CACHE PATH "Qt6 plugin install root")
endif()
if(NOT KDE_INSTALL_DATADIR)
    set(KDE_INSTALL_DATADIR "/usr/share" CACHE PATH "KDE data install root")
endif()

set(CMAKE_LIBRARY_OUTPUT_DIRECTORY ${CMAKE_BINARY_DIR}/lib)

kcoreaddons_add_plugin(pdm_dolphin_plugin
    SOURCES
        pdmfileitemaction.cpp
        pdmfileitemaction.h
    INSTALL_NAMESPACE "kf6/kfileitemaction"
)

target_sources(pdm_dolphin_plugin PRIVATE pdmfileitemaction.json)

target_link_libraries(pdm_dolphin_plugin PRIVATE
    KF6::CoreAddons
    KF6::I18n
    KF6::KIOWidgets
    KF6::WidgetsAddons
    Qt6::Network
)

# KService metadata so Dolphin/KF discovers the plugin.
install(FILES pdmfileitemaction.desktop
    DESTINATION ${KDE_INSTALL_DATADIR}/kf6/kfileitemaction)
