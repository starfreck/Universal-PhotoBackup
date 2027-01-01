cmake_minimum_required(VERSION 3.20)
project(universal-photobackup-kde VERSION 0.4.0 LANGUAGES CXX)
if(DEFINED APP_VERSION_OVERRIDE)
    set(APP_VERSION "${APP_VERSION_OVERRIDE}")
else()
    set(APP_VERSION "${PROJECT_VERSION}")
endif()

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_AUTOMOC ON)

find_package(Qt6 REQUIRED COMPONENTS Core Gui Qml Quick QuickControls2)

qt_add_executable(universal-photobackup-kde
    src/main.cpp
)

qt_add_resources(universal-photobackup-kde "qml"
    PREFIX "/"
    BASE "src"
    FILES
        src/Main.qml
)

qt_add_resources(universal-photobackup-kde "assets"
    PREFIX "/"
    BASE "${CMAKE_CURRENT_SOURCE_DIR}/../.."
    FILES
        "${CMAKE_CURRENT_SOURCE_DIR}/../../assets/icon.svg"
)

target_compile_definitions(universal-photobackup-kde PRIVATE APP_VERSION="${APP_VERSION}")

target_link_libraries(universal-photobackup-kde PRIVATE
    Qt6::Core
    Qt6::Gui
    Qt6::Qml
    Qt6::Quick
    Qt6::QuickControls2
)
